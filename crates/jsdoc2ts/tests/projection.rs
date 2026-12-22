use jsdoc2ts::{project, schema};

/// 只用 `JSDOC2TS_SCHEMA`（可选）或仓库内的合成夹具，不引用任何外部语料。
fn load_schema() -> schema::Schema {
    let src = match std::env::var("JSDOC2TS_SCHEMA") {
        Ok(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("JSDOC2TS_SCHEMA={p}: {e}")),
        Err(_) => std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema.graphql"
        ))
        .expect("fixture schema"),
    };
    schema::parse(&src)
}

fn shape_of(sc: &schema::Schema, query: &str) -> project::ProjectionReport {
    shape_of_named(sc, query, None)
}

fn shape_of_named(
    sc: &schema::Schema,
    query: &str,
    op_name: Option<&str>,
) -> project::ProjectionReport {
    let mut rep = project::ProjectionReport::default();
    let site = project::CallSite {
        file: "routes/test.js".to_string(),
        line: 1,
        root_var: Some("resp".to_string()),
        op_name: op_name.map(|s| s.to_string()),
        query: format!("`{query}`"),
        var_end: 0,
        has_annotation: false,
        json_parse: false,
    };
    project::project_call(sc, &site, &mut rep);
    rep
}

#[test]
fn nested_selection_expands() {
    let sc = load_schema();
    let rep = shape_of(
        &sc,
        r#"query { a: items(ids: ["1"]) { meta { code } detail { flag } } }"#,
    );
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
    let shape = &rep.samples[0];
    assert_eq!(shape.fields[0].0, "a", "别名应保留");
    let ts = &shape.fields[0].1;
    println!("a: {ts}");
    assert!(ts.starts_with("Array<"), "items 是列表: {ts}");
    assert!(ts.contains("code"), "嵌套字段丢失: {ts}");
    assert!(ts.contains("flag"), "嵌套字段丢失: {ts}");
    assert_eq!(rep.unresolved, 0, "{:?}", rep.unresolved_samples);
}

#[test]
fn all_root_fields_are_kept() {
    // 根层多个别名指向同一字段：三个都必须留在形状里（曾经只取第一个，另两个字段从类型里消失）
    let sc = load_schema();
    let rep = shape_of(
        &sc,
        r#"query { q1: items(ids: ["1"]) { meta { code } } q2: items(ids: ["2"]) { detail { flag } } }"#,
    );
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
    let shape = &rep.samples[0];
    let names: Vec<&str> = shape.fields.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(names, vec!["q1", "q2"], "{:?}", shape.fields);
    assert!(shape.fields[0].1.contains("code"), "{:?}", shape.fields);
    assert!(shape.fields[1].1.contains("flag"), "{:?}", shape.fields);
}

#[test]
fn custom_scalar_falls_back_to_any() {
    // SDL 的自定义标量（夹具里的 `scalar Id`）在 TS 里没有声明；发裸名字只会得到 TS2304
    let sc = load_schema();
    let rep = shape_of(&sc, r#"query { ids }"#);
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
    let ts = &rep.samples[0].fields[0].1;
    assert_eq!(ts, "Array<any>", "自定义标量应落 any: {ts}");
    assert_eq!(rep.unresolved, 0, "{:?}", rep.unresolved_samples);
}

#[test]
fn dynamic_selection_stops() {
    let sc = load_schema();
    let rep = shape_of(&sc, r#"query { items(ids: ["1"]) { ${fields} } }"#);
    assert_eq!(
        rep.dynamic, 1,
        "应识别为动态选择集: {:?}",
        rep.unresolved_samples
    );
    assert_eq!(rep.shapes, 1);
}

#[test]
fn nested_list_root() {
    let sc = load_schema();
    let rep = shape_of(&sc, r#"query { rows(sql: "select 1") }"#);
    assert_eq!(rep.shapes, 1);
    let ts = &rep.samples[0].fields[0].1;
    println!("rows: {ts}");
    assert_eq!(ts, "Array<Array<string>>");
}

#[test]
fn unknown_root_field_is_reported() {
    let sc = load_schema();
    let rep = shape_of(&sc, r#"query { not_a_real_field { a } }"#);
    assert_eq!(rep.shapes, 0);
    assert!(rep
        .unresolved_samples
        .iter()
        .any(|s| s.contains("不在 SDL")));
}

#[test]
fn argument_interpolation_is_not_dynamic() {
    let sc = load_schema();
    let rep = shape_of(&sc, r#"query { items(ids: ["${id}"]) { meta { code } } }"#);
    assert_eq!(rep.dynamic, 0, "参数里的插值不算动态选择集");
    assert_eq!(rep.shapes, 1);
}

#[test]
fn fragment_spread_expands_into_parent() {
    let sc = load_schema();
    // fragment 定义写在 operation 之后，解析前必须先把定义收进来
    let rep = shape_of(
        &sc,
        r#"query { items(ids: ["1"]) { ...ItemParts } }
fragment ItemParts on Item { meta { code } detail { flag } }"#,
    );
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
    let ts = &rep.samples[0].fields[0].1;
    println!("spread: {ts}");
    assert!(ts.contains("code"), "片段字段丢失: {ts}");
    assert!(ts.contains("flag"), "片段字段丢失: {ts}");
    assert_eq!(rep.unresolved, 0, "{:?}", rep.unresolved_samples);
}

#[test]
fn inline_fragment_expands_into_parent() {
    let sc = load_schema();
    let rep = shape_of(
        &sc,
        r#"query { items(ids: ["1"]) { ... on Item { meta { code } } } }"#,
    );
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
    let ts = &rep.samples[0].fields[0].1;
    println!("inline: {ts}");
    assert!(ts.contains("code"), "内联片段字段丢失: {ts}");
    assert_eq!(rep.unresolved, 0, "{:?}", rep.unresolved_samples);
}

#[test]
fn missing_fragment_degrades_to_dynamic() {
    let sc = load_schema();
    // 片段没定义：字段不可知，只能标动态，不能猜
    let rep = shape_of(&sc, r#"query { items(ids: ["1"]) { ...Nope } }"#);
    assert_eq!(rep.dynamic, 1, "{:?}", rep.unresolved_samples);
}

#[test]
fn fragment_cycle_does_not_hang() {
    let sc = load_schema();
    let rep = shape_of(
        &sc,
        r#"query { items(ids: ["1"]) { ...A } }
fragment A on Item { ...B }
fragment B on Item { ...A }"#,
    );
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
}

#[test]
fn scan_operations_counts_top_level_only() {
    // 匿名选择集算一个 operation；fragment 定义不算；`#` 注释当空白
    let ops = project::scan_operations(
        "# 头部注释\n{ rows(sql: \"1\") }\nfragment F on Item { meta { code } }",
    );
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(ops[0].kind, "query");
    assert!(ops[0].name.is_none());

    let two = project::scan_operations(
        "query A($id: Id!) { items(ids: [$id]) { meta { code } } }\nmutation B { rows(sql: \"x\") }",
    );
    assert_eq!(two.len(), 2, "{two:?}");
    assert_eq!(two[0].name.as_deref(), Some("A"));
    assert_eq!(two[1].kind, "mutation");
    assert_eq!(two[1].name.as_deref(), Some("B"));
}

#[test]
fn multi_operation_without_name_is_not_guessed() {
    let sc = load_schema();
    let doc = "query A { rows(sql: \"1\") }\nquery B { items(ids: [\"1\"]) { meta { code } } }";
    let rep = shape_of(&sc, doc);
    assert_eq!(
        rep.shapes, 0,
        "多 operation 不该猜第一个: {:?}",
        rep.unresolved_samples
    );
    let why = rep.unresolved_samples.first().expect("应记未解析样本");
    assert!(why.contains("2 个 operation"), "{why}");
    assert!(why.contains("operationName"), "{why}");
}

#[test]
fn multi_operation_picks_named_one() {
    let sc = load_schema();
    let doc = "query A { rows(sql: \"1\") }\nquery B { items(ids: [\"1\"]) { meta { code } } }";

    let rep = shape_of_named(&sc, doc, Some("B"));
    assert_eq!(rep.shapes, 1, "{:?}", rep.unresolved_samples);
    let ts = &rep.samples[0].fields[0].1;
    assert!(ts.starts_with("Array<"), "B 应走 items 列表: {ts}");
    assert!(ts.contains("code"), "B 的嵌套字段丢失: {ts}");

    // 指名第一个同样生效：形状跟着名字走，不跟位置走
    let rep_a = shape_of_named(&sc, doc, Some("A"));
    assert_eq!(rep_a.samples[0].fields[0].0, "rows");
}

#[test]
fn unknown_operation_name_is_reported() {
    let sc = load_schema();
    let doc = "query A { rows(sql: \"1\") }\nquery B { rows(sql: \"2\") }";
    let rep = shape_of_named(&sc, doc, Some("Nope"));
    assert_eq!(rep.shapes, 0);
    let why = rep.unresolved_samples.first().expect("应记未解析样本");
    assert!(why.contains("operationName `Nope` 不在文档里"), "{why}");
}

#[test]
fn json_parse_field_becomes_any() {
    // `@json_parse`：服务端把 JSON 字符串解析成对象，SDL 的 `String` 不成立
    let sc = load_schema();
    let rep = shape_of(
        &sc,
        "{ items(ids: [\"1\"]) { meta { code } detail @json_parse { flag } } }",
    );
    let shape = rep.samples.first().expect("应当产出形状");
    let text = shape.render();
    assert!(!text.contains("detail: {"), "{text}");
    assert!(text.contains("detail"), "{text}");
}

#[test]
fn to_flat_field_becomes_any() {
    // `@to_flat`：嵌套键被压成 `a__b`，结构投影必然与运行时不一致
    let sc = load_schema();
    let rep = shape_of(&sc, "{ items(ids: [\"1\"]) @to_flat { meta { code } } }");
    let shape = rep.samples.first().expect("应当产出形状");
    let text = shape.render();
    assert!(!text.contains("meta: {"), "不应展开嵌套: {text}");
}

#[test]
fn nth_field_is_not_a_list() {
    // `@nth(pos: N)` 只取单个元素：发 `Array<T>` 会让取用点把对象当数组
    let sc = load_schema();
    let rep = shape_of(
        &sc,
        "{ items(ids: [\"1\"]) @nth(pos: 0) { meta { code } } }",
    );
    let text = rep.samples.first().expect("形状").render();
    assert!(!text.contains("Array<"), "{text}");
}
