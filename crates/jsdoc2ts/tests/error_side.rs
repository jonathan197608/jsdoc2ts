//! R42′ 错误侧：边界归一化 / 协议消费点 / 非 Error 抛出分级。

use jsdoc2ts::error;
use jsdoc2ts::report::{ProblemKind, Severity};

fn kinds(src: &str) -> Vec<(ProblemKind, Severity)> {
    error::analyze_source("t.js", src)
        .findings
        .into_iter()
        .map(|f| (f.kind, f.severity))
        .collect()
}

fn count(src: &str, k: ProblemKind, s: Option<Severity>) -> usize {
    kinds(src)
        .into_iter()
        .filter(|(kk, ss)| *kk == k && s.map(|x| x == *ss).unwrap_or(true))
        .count()
}

#[test]
fn unnormalized_catch_reads_message() {
    let src = r#"
export async function main(req) {
    try {
        return req.a;
    } catch (e) {
        debug(`失败 ${e.message}`);
    }
}
"#;
    assert_eq!(count(src, ProblemKind::UnnormalizedBoundary, None), 1);
}

#[test]
fn normalized_catch_is_clean() {
    let src = r#"
export async function main(req) {
    try {
        return req.a;
    } catch (e) {
        const err = e instanceof Error ? e : new Error(String(e));
        debug(`失败 ${err.message}`);
    }
}
"#;
    assert_eq!(count(src, ProblemKind::UnnormalizedBoundary, None), 0);
}

#[test]
fn reassigned_param_counts_as_normalized() {
    let src = r#"
export async function main(req) {
    try {
        return req.a;
    } catch (e) {
        if (!(e instanceof Error)) e = new Error(String(e));
        debug(e.message);
    }
}
"#;
    assert_eq!(count(src, ProblemKind::UnnormalizedBoundary, None), 0);
}

#[test]
fn protocol_compare_is_block() {
    let src = r#"
export async function main(req) {
    try {
        return req.a;
    } catch (e) {
        const err = e instanceof Error ? e : new Error(String(e));
        if (typeof e === "string") return 1;
        if (err.message === "boom") return 2;
        if (err.message.indexOf("boom") >= 0) return 3;
        return String(err);
    }
}
"#;
    // `typeof e === "string"` 一处；`err.message === ...` 与 `indexOf` 作用在归一后的
    // Error 上，按字符串处理错误 → 也算协议点（迁移后仍是 string，故此处只断言 typeof 那条）
    let proto = count(src, ProblemKind::ErrorProtocolCompare, None);
    assert!(proto >= 1, "应至少抓到 typeof 守卫，实际 {proto}");
    assert_eq!(
        count(
            src,
            ProblemKind::ErrorProtocolCompare,
            Some(Severity::Block)
        ),
        proto
    );
}

#[test]
fn string_throw_in_main_blocks() {
    let src = r#"
export async function main(req) {
    if (!req.a) throw "缺少参数";
}
"#;
    assert_eq!(
        count(src, ProblemKind::NonErrorThrow, Some(Severity::Block)),
        1
    );
}

#[test]
fn string_throw_in_file_without_catch_blocks_even_when_nested() {
    let src = r#"
function helper(x) {
    throw `bad ${x}`;
}
export async function main(req) {
    return helper(req.a);
}
"#;
    assert_eq!(
        count(src, ProblemKind::NonErrorThrow, Some(Severity::Block)),
        1
    );
}

#[test]
fn nested_throw_downgrades_when_file_has_catch() {
    let src = r#"
function helper(x) {
    throw `bad ${x}`;
}
export async function main(req) {
    try {
        return helper(req.a);
    } catch (e) {
        const err = e instanceof Error ? e : new Error(String(e));
        return err.message;
    }
}
"#;
    assert_eq!(
        count(src, ProblemKind::NonErrorThrow, Some(Severity::Block)),
        0
    );
    assert_eq!(
        count(src, ProblemKind::NonErrorThrow, Some(Severity::Warn)),
        1
    );
}

#[test]
fn error_throw_is_clean() {
    let src = r#"
export async function main(req) {
    if (!req.a) throw new Error("缺少参数");
    throw new TypeError("x");
}
"#;
    assert_eq!(count(src, ProblemKind::NonErrorThrow, None), 0);
    let f = error::analyze_source("t.js", src);
    assert_eq!(f.stats.throws, 2);
    assert_eq!(f.stats.throw_error, 2);
    assert_eq!(f.stats.fns_throwable, 1);
    // 有 throw、无 catch → 一个未承接
    assert_eq!(f.stats.fns_uncaught, 1);
}

#[test]
fn template_interpolation_is_warn_not_block() {
    let src = r#"
export async function main(req) {
    try {
        return req.a;
    } catch (e) {
        debug(`异常: ${e}`);
    }
}
"#;
    assert_eq!(
        count(
            src,
            ProblemKind::ErrorProtocolCompare,
            Some(Severity::Block)
        ),
        0
    );
    assert_eq!(
        count(src, ProblemKind::ErrorProtocolCompare, Some(Severity::Warn)),
        1
    );
}

#[test]
fn declared_error_but_throws_string_blocks() {
    let src = r#"
/**
 * @throws {Error} 参数缺失
 */
export function read(req) {
    if (!req.a) throw "缺少参数";
}
"#;
    assert_eq!(
        count(src, ProblemKind::ThrowsMismatch, Some(Severity::Block)),
        1
    );
}

#[test]
fn declared_error_and_throws_error_is_clean() {
    let src = r#"
/**
 * @throws {Error} 参数缺失
 */
export function read(req) {
    if (!req.a) throw new Error("缺少参数");
}
"#;
    assert_eq!(count(src, ProblemKind::ThrowsMismatch, None), 0);
}

#[test]
fn declared_string_but_throws_error_warns() {
    let src = r#"
/**
 * @throws {string} 参数缺失
 */
export function read(req) {
    if (!req.a) throw new Error("缺少参数");
}
"#;
    assert_eq!(
        count(src, ProblemKind::ThrowsMismatch, Some(Severity::Warn)),
        1
    );
}

#[test]
fn business_error_class_is_message_bearing_in_both_directions() {
    let src = r#"
/**
 * @throws {Error} 业务错
 */
export function read(req) {
    throw new BizError("x");
}
"#;
    // 原生 Error 与业务错误类互换不算不相交
    assert_eq!(count(src, ProblemKind::ThrowsMismatch, None), 0);
}

#[test]
fn no_throws_tag_means_no_judgement() {
    let src = r#"
export function read(req) {
    throw "缺少参数";
}
"#;
    assert_eq!(count(src, ProblemKind::ThrowsMismatch, None), 0);
}

#[test]
fn declared_is_reported_on_the_fn_summary() {
    let src = r#"
/**
 * @throws {Error} 参数缺失
 */
export function read(req) {
    throw "缺少参数";
}
"#;
    let f = error::analyze_source("t.js", src);
    assert_eq!(f.fns.len(), 1);
    assert_eq!(f.fns[0].declared.len(), 1);
    assert!(!f.fns[0].has_message);
}
