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
    let mut rep = project::ProjectionReport::default();
    let site = project::CallSite {
        file: "routes/test.js".to_string(),
        line: 1,
        root_var: Some("resp".to_string()),
        op: String::new(),
        query: format!("`{query}`"),
        var_end: 0,
        has_annotation: false,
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
