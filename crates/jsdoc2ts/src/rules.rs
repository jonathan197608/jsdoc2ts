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
        // R31：声明覆盖证据 → 按声明；证据超出声明 → `jsdoc_mismatch`（声明侧缺陷，改注释即可）。
        // 只按"类型类别"判，不比对象形状：形状差异是 R20′（子集取富者/字段并）的正常结果，
        // 拿去指控声明只会制造噪音。
        if let Some(d) = &s.declared {
            // 箭头函数的 JSDoc 归属不可靠（`@returns` 可能写在外层函数上），不指控声明
            if !contextual {
                if let Some(ev) = s.evidence.iter().find(|ev| !decl_covers(d, ev)) {
                    out.push(Problem {
                        kind: ProblemKind::JsdocMismatch,
                        file: f.file.clone(),
                        line: f.line,
                        col: 0,
                        severity: Default::default(),
                        detail: format!(
                            "{} {}:{} 声明 {} 但证据 {}（R31 jsdoc_mismatch，应改声明）",
                            fname(f),
                            s.kind.as_str(),
                            s.name,
                            d.render(),
                            ev.render()
                        ),
                    });
                }
            }
        }
        // R27′ 只管返回位：`string | string[]` 这类入参联合是合法 TS，不构成 incoherent。
        if s.kind == SlotKind::Ret {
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

/// R31 的粗粒度类别：只分到能"改注释"这一层，不进对象形状。
fn shape_class(t: &Ty) -> &'static str {
    match t {
        Ty::Str => "string",
        Ty::Num => "number",
        Ty::Bool => "boolean",
        Ty::Array(_) => "array",
        Ty::Obj(_) | Ty::AnyObj | Ty::Rec(_) | Ty::Partial(_) => "object",
        Ty::Fn(..) => "function",
        Ty::Union(_) | Ty::Poly(_) => "union",
        Ty::Named(_) => "named",
        Ty::Opt(inner) => shape_class(inner),
        Ty::Null | Ty::Undefined => "nullish",
        Ty::Unknown | Ty::Conflict(_) => "any",
    }
}

/// 声明是否覆盖证据。
///
/// `named`（typedef 未展开）与 `any`（⊥ / 已冲突）一律算覆盖——不拿不知道去指控声明。
/// `union` 声明按"任一臂覆盖"算（`T | null` 的证据是 `T` 时应当通过）。
fn decl_covers(declared: &Ty, ev: &Ty) -> bool {
    if let Ty::Union(arms) = declared {
        return arms.iter().any(|a| decl_covers(a, ev));
    }
    if let Ty::Union(arms) = ev {
        return arms.iter().all(|a| decl_covers(declared, a));
    }
    let (d, e) = (shape_class(declared), shape_class(ev));
    // `named` 两侧都算覆盖：typedef 未展开、`new Route(...)` 这类构造实例也不比形状
    matches!(d, "any" | "named") || matches!(e, "any" | "named") || d == e
}

pub fn fname(f: &FnReport) -> String {
    if f.name.is_empty() {
        format!("{}#{}", f.kind, f.line)
    } else {
        f.name.clone()
    }
}
