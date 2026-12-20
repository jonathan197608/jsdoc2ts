//! JSDoc 类型表达式解析：语料里出现的每种写法都要能落到确定的 `Ty`。

use jsdoc2ts::ty::{self, Ty};

fn p(s: &str) -> Ty {
    ty::parse_jsdoc(s)
}

#[test]
fn primitives_and_arrays() {
    assert_eq!(p("{string}").render(), "string");
    assert_eq!(p("{String}").render(), "string");
    assert_eq!(p("{number}").render(), "number");
    assert_eq!(p("{boolean}").render(), "boolean");
    assert_eq!(p("{true}").render(), "boolean");
    assert_eq!(p("{Array<string>}").render(), "string[]");
    assert_eq!(p("{string[]}").render(), "string[]");
    assert_eq!(p("{Array.<string>}").render(), "string[]");
    assert_eq!(p("{Object|null}").render(), "Record<string, any> | null");
}

#[test]
fn nested_generics() {
    assert_eq!(p("{Array<Array<string>>}").render(), "string[][]");
    assert_eq!(p("{Promise<Order>}").render(), "Order");
    assert_eq!(
        p("{Record<string, number>}").render(),
        "Record<string, number>"
    );
    assert_eq!(
        p("{Object<string,Array<string>>}").render(),
        "Record<string, string[]>"
    );
    // `Array.<Object>` 这类旧写法
    assert_eq!(p("{Array.<Object>}").render(), "Record<string, any>[]");
}

#[test]
fn inline_object_literal() {
    assert_eq!(
        p("{{a: string, b?: number}}").render(),
        "{ a: string; b: number }"
    );
    assert_eq!(p("{{success: boolean}}").render(), "{ success: boolean }");
}

#[test]
fn quoted_keys_render_as_valid_ts() {
    // 非标识符键（中文、空格、数字开头）必须加引号才是合法 TS
    let t = p("{{审批通过: Policy, 转人工: Policy,所有策略:Array<Policy>}}");
    let r = t.render();
    assert!(r.contains("\"审批通过\": Policy"), "{r}");
    assert!(r.contains("\"所有策略\": Policy[]"), "{r}");
}

#[test]
fn union_before_brace_strip() {
    // `{{...}|null}`：`|` 在外层括号内、内层对象之后，必须先按 `|` 拆
    let t = p("{{ msg: string, code: string}|null}");
    assert_eq!(t.render(), "{ msg: string; code: string } | null");
    // 多层嵌套也要保住
    let t2 = p("{{a: {b: string}}|null}");
    assert_eq!(t2.render(), "{ a: { b: string } } | null");
}

#[test]
fn string_literal_type_is_string() {
    assert_eq!(p("{\"\"}").render(), "string");
    assert_eq!(p("{'AGENCYCUST'}").render(), "string");
}

#[test]
fn broken_type_text_is_not_a_type_name() {
    assert!(!ty::is_type_ident("{ a: string }"));
    assert!(!ty::is_type_ident("numberCard,phoneType:String"));
    assert!(ty::is_type_ident("Route"));
    assert!(ty::is_type_ident("Policy"));
    assert!(ty::is_type_ident("_x1"));
}
