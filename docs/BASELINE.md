# `baseline.json` — 债务基线的文件格式

基线文件**放语料仓**（和 `jsdoc2ts.toml` 同目录），本仓库只定义 schema、不存任何基线数据。

## 语义

一句话：基线里的每个键都是**只许降不许升**的债务量，任一项上涨即回归（`exit 1`）。

- 只装**债务**，不装规模。文件数、函数数、槽总数会随语料正常增长，涨了不该判红，所以不入基线。
- 基线记一份「产生它的语料 sha」。当前语料 sha 与它不一致时判 `stale`：**只打印警告、不挡门禁**
  （手动同步语料最容易犯的错，就是拿上个月的副本比这个月的基线）。
- 语料仓没有 `.corpus-rev` 时 `corpus_rev` 为空串，永远不判 `stale`。

## 格式

```json
{
  "schema": 1,
  "tool_version": "0.1.1",
  "corpus_rev": "3f9c1ab…",
  "metrics": {
    "debt.rows": 545,
    "problems.non_error_throw": 434,
    "problems.non_error_throw.block": 104,
    "errors.throw_string": 434,
    "projection.missing_field": 12
  }
}
```

| 字段 | 说明 |
|---|---|
| `schema` | 格式版本。**加键不改它**（旧工具读新文件：多出的键当 0 比，等于"允许"），改语义才 +1。工具遇到比自己高的 `schema` 直接报错，不猜 |
| `tool_version` | 产生基线的工具版本，仅供追溯，**不参与比对** |
| `corpus_rev` | 产生基线的语料 sha（`.corpus-rev` 内容），用于判 `stale`。可空 |
| `metrics` | 键 → 计数。键是稳定的路径式名字，值是非负整数 |

## 键表

工具当前会写下面这些键；没出现的键视为 0（即"这项没有债"）。

| 键 | 含义 |
|---|---|
| `problems.<kind>` | 该 `ProblemKind` 的发现数（含 warn） |
| `problems.<kind>.block` | 其中 `severity=block` 的数量。**只在 block ≠ 总数时才写**，否则省略 |
| `debt.rows` | 债务账本行数（`any` 槽 + 未解析命名类型） |
| `projection.unresolved` | L4 投影未解析的选择集 |
| `projection.dynamic` | 含 `${...}` 插值、整层停降的投影 |
| `projection.missing_field` | 查询选了 SDL 里没有的字段（schema 漂移） |
| `errors.throw_string` | 抛非 Error 的站点数 |
| `errors.catches_unnormalized` | 未归一化就读 `.message`/`.code` 的 `catch` 层数 |
| `errors.protocol_points` | 按字符串消费错误的站点数 |
| `errors.fns_uncaught` | 可抛且没有任何承接的函数数 |

`<kind>` 取值见 `ProblemKind::code()`：`parse_error`、`node_builtin_import`、`unresolved_import`、
`mixed_module_syntax`、`dynamic_import`、`dynamic_require`、`io_error`、`missing_annotation`、
`unresolved_named_type`、`union_incoherent`、`sentinel_idiom`、`opaque_named_type`、
`malformed_jsdoc_type`、`unnormalized_boundary`、`non_error_throw`、`error_protocol_compare`、
`throws_mismatch`。

## 用法

```powershell
# 生成/刷新基线（默认写到配置目录下的 baseline.json）
cargo jsdoc2ts baseline --config jsdoc2ts.toml

# 显式指定路径
cargo jsdoc2ts baseline --config jsdoc2ts.toml --out ./baseline.json
```

配置侧开一个键即可启用比对：

```toml
[gate]
baseline = "baseline.json"   # 相对 jsdoc2ts.toml 所在目录；留空 = 不比对
```

启用后 `analyze` / `check` / `build` 都会先跑门禁、再比基线：

```
baseline: up=1 down=0 REGRESSED
  +45 debt.rows 500 → 545
fail-close: 债务相对 baseline 上涨，退出码 1
```

- 配置了 `baseline` 但文件不存在 → `exit 2`（配置错误，不静默跳过）。
- `--mode loose` 时基线只打印、不挡门禁，与冻结检查一致。
- 下降的行也会打印（最多 5 行），方便看"这个版本还了多少债"。

## 刷新时机

基线**只在债主动下降时刷新**。修完一批注释后：

1. `cargo jsdoc2ts analyze` 确认 `up=0`（不允许带着回归刷基线）；
2. `cargo jsdoc2ts baseline` 写新基线，连同语料改动一起提交到语料仓；
3. 语料 sha 变了就顺带更新 `.corpus-rev`。

工具升级若引入新的 `ProblemKind`，新键会从 0 起算——**首次出现时必然是上涨**，这是有意的：
新规则发现的存量问题要记账，不能悄悄淹没在旧基线里。
