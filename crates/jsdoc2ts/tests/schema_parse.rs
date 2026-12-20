use jsdoc2ts::schema;

/// 只用 `JSDOC2TS_SCHEMA`（可选）或仓库内的合成夹具，不引用任何外部语料。
fn schema_src() -> String {
    match std::env::var("JSDOC2TS_SCHEMA") {
        Ok(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("JSDOC2TS_SCHEMA={p}: {e}")),
        Err(_) => std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema.graphql"
        ))
        .expect("fixture schema"),
    }
}

#[test]
fn parse_schema() {
    let src = schema_src();
    let sc = schema::parse(&src);
    println!(
        "types={} query_root={} mutation_root={}",
        sc.types.len(),
        sc.query_root,
        sc.mutation_root
    );

    assert!(!sc.query_root.is_empty(), "query root 必须解析出来");
    assert!(!sc.types.is_empty(), "至少要解析出一个类型");
    let rows = sc.field(&sc.query_root, "rows").expect("QueryRoot.rows");
    println!("rows.render={}", rows.render());
    assert_eq!(rows.render(), "[[String!]!]!");

    // 任意 schema 都必须满足：列表括号成对
    let mut bad = Vec::new();
    for (tn, t) in &sc.types {
        for (fn_, r) in &t.fields {
            let rend = r.render();
            if rend.matches('[').count() != rend.matches(']').count() {
                bad.push(format!("{tn}.{fn_} -> {rend}"));
            }
        }
    }
    println!("bad={}", bad.len());
    for b in bad.iter().take(10) {
        println!("  {b}");
    }
    assert!(bad.is_empty(), "unbalanced list rendering");
}

#[test]
fn one_line_type_body_is_parsed() {
    let sc = schema::parse(r#"type Item { meta: ItemMeta detail: ItemDetail }"#);
    assert_eq!(sc.kind_of("Item"), Some(schema::Kind::Object));
    let f = sc.field("Item", "meta").expect("meta 字段");
    assert_eq!(f.base_name(), "ItemMeta");
    assert_eq!(
        sc.field("Item", "detail").map(|t| t.base_name()),
        Some("ItemDetail")
    );
}

#[test]
fn one_line_enum_body_is_parsed() {
    let sc = schema::parse(r#"enum Flavor { A B C }"#);
    assert_eq!(sc.kind_of("Flavor"), Some(schema::Kind::Enum));
    assert_eq!(sc.types.get("Flavor").unwrap().values, vec!["A", "B", "C"]);
}

#[test]
fn one_line_input_body_is_parsed() {
    let sc = schema::parse(r#"input Filter { code: String flag: Boolean }"#);
    assert_eq!(sc.kind_of("Filter"), Some(schema::Kind::Input));
    assert_eq!(
        sc.field("Filter", "flag").map(|t| t.base_name()),
        Some("Boolean")
    );
}
