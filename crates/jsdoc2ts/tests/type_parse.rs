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
fn unknown_signature_function_is_callable() {
    // `{Function}` / `{function}` 是"签名未知的可调用值"：必须发成可传参的调用签名，
    // 发成 `() => any` 会让每个真实回调（如 verifyFuncTemplate(verify, req)）报 TS2345。
    assert_eq!(p("{Function}").render(), "(...args: any[]) => any");
    assert_eq!(p("{function}").render(), "(...args: any[]) => any");
    // 带参签名仍按真实参数表发，形参补占位名（`(string)` 会被 TS 读成参数名）。
    assert_eq!(
        Ty::Fn(vec![Ty::Str], Box::new(Ty::Unknown)).render(),
        "(arg0: string) => any"
    );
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
fn record_with_literal_union_value() {
    // 值位置是字符串字面量联合时必须原样保留：降级成 `string` 会丢掉键白名单，
    // `date[method]()` 这类动态取值立刻回退成 TS7053。
    assert_eq!(
        p("{Record<string, 'getFullYear'|'getMonth'>}").render(),
        "Record<string, 'getFullYear'|'getMonth'>"
    );
    assert_eq!(
        p("{Record<string, \"a\"|\"b\">}").render(),
        "Record<string, \"a\"|\"b\">"
    );
    // 值位置是普通类型时仍走结构化路径，别被引号分支截走
    assert_eq!(
        p("{Record<string, Array<string>>}").render(),
        "Record<string, string[]>"
    );
}

#[test]
fn inline_object_literal() {
    assert_eq!(
        p("{{a: string, b?: number}}").render(),
        "{ a: string; b?: number }"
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

#[test]
fn set_is_not_an_array() {
    // `Set<string>` 发成 `string[]` 会丢 `.size`/`.add`/`.has`（语料 TS2339 一批）
    let t = jsdoc2ts::ty::parse_jsdoc("Set<string>");
    assert_eq!(t.render(), "Set<string>", "{t:?}");
    let r = jsdoc2ts::ty::parse_jsdoc("ReadonlySet<Order>");
    assert_eq!(r.render(), "Set<Order>", "{r:?}");
}

#[test]
fn optional_key_in_inline_object_survives() {
    // `{a: string, b?: number}` 的 `?` 必须落到 TS 的可选属性上：
    // 丢了就把"可能不给"变成"必须给"，每个只构造部分字段的 return 都报 TS2741。
    let t = jsdoc2ts::ty::parse_jsdoc("{result: string, errMsg?: string, uptranseq?: string}");
    assert_eq!(
        t.render(),
        "{ result: string; errMsg?: string; uptranseq?: string }",
        "{t:?}"
    );
    let n = jsdoc2ts::ty::parse_jsdoc("{success: boolean, message?: string}");
    assert_eq!(
        n.render(),
        "{ success: boolean; message?: string }",
        "{n:?}"
    );
}

#[test]
fn empty_literal_join_relaxes_shape() {
    // `return {}` / `return [{}, {}]` 是"这条分支什么都没给"的证据：
    // 与有形状的分支 join 时键要变可选，否则工具拿自己一条分支去否证另一条（TS2741）。
    // 注意 `{}` 字面量在槽里是 `Obj([])`；`parse_jsdoc("{}")` 是 AnyObj（`Object` 语义），两者不同。
    let empty = jsdoc2ts::ty::Ty::Obj(Vec::new());
    let shape = jsdoc2ts::ty::parse_jsdoc("{resultMsg: string}");
    let j = jsdoc2ts::ty::join(&empty, &shape);
    assert_eq!(j.render(), "{ resultMsg?: string }", "{j:?}");
    // 顺序无关
    let j2 = jsdoc2ts::ty::join(&shape, &empty);
    assert_eq!(j2.render(), "{ resultMsg?: string }", "{j2:?}");
}

#[test]
fn prefix_nullable_and_bracket_array() {
    // `{?T}` 是 JSDoc 的前缀可空写法，与 `{T|null}` 同义
    assert_eq!(p("{?string}").render(), "string | null");
    assert_eq!(p("{?Array<string>}").render(), "string[] | null");
    // `[T]` 是 JSDoc 的数组前缀简写（对象元素按既有渲染规则加括号）
    assert_eq!(p("{[{a: string}]}").render(), "({ a: string })[]");
    assert_eq!(p("{[string]}").render(), "string[]");
}

#[test]
fn function_signature_with_param_names() {
    // Closure 风格的形参名要在顶层冒号处切开，只取类型侧；
    // 渲染时补占位名 argN：TS 把 `(NumberCard, string)` 读成参数名 → TS7051
    assert_eq!(
        p("{function(numberCard:NumberCard, phoneType:String)}").render(),
        "(arg0: NumberCard, arg1: string) => any"
    );
    assert_eq!(
        p("{function(a: string): boolean}").render(),
        "(arg0: string) => boolean"
    );
    // 对象类型自带冒号时不能被当形参名
    assert_eq!(
        p("{function(cfg: {a: string})}").render(),
        "(arg0: { a: string }) => any"
    );
}

#[test]
fn sentinel_union_is_not_incoherent() {
    use jsdoc2ts::ty::{classify_union, UnionClass};
    // R19′：`payload | boolean` 是"值或缺席"，与 `T | null` 同价
    let u = p("{*|boolean}");
    match u {
        Ty::Union(arms) => assert_eq!(classify_union(&arms), UnionClass::Sentinel),
        other => panic!("{other:?}"),
    }
    let n = p("{number|boolean}");
    match n {
        Ty::Union(arms) => assert_eq!(classify_union(&arms), UnionClass::Sentinel),
        other => panic!("{other:?}"),
    }
    // 两臂都不是 boolean 的真 incoherent 仍要拦
    let bad = p("{string|number}");
    match bad {
        Ty::Union(arms) => assert_eq!(classify_union(&arms), UnionClass::Incoherent),
        other => panic!("{other:?}"),
    }
}

#[test]
fn intersection_stays_verbatim() {
    // 交叉是合法 TS 类型串：JSDoc 没有交叉语法，但契约与用法冲突时
    // 实参要断到 `Order & Record<string, any>` 本身才能满足 R34 打开的形参
    assert_eq!(
        p("{Order & Record<string, any>}").render(),
        "Order & Record<string, any>"
    );
    // `&` 优先于 `|`：交叉只作用在各自的分支上
    assert_eq!(p("{A & B|null}").render(), "A & B | null");
    // 交叉串不能被当成标识符洗成 Record<string, any>
    assert!(ty::is_rendered_generic("Order & Record<string, any>"));
}
