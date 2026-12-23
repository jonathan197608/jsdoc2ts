//! jsdoc2ts 配置：唯一输入是语料仓里的 `jsdoc2ts.toml`。

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub tool: Tool,
    pub corpus: Corpus,
    #[serde(default)]
    pub entry: Vec<Entry>,
    #[serde(default)]
    pub libs: Libs,
    #[serde(default)]
    pub alias: BTreeMap<String, String>,
    #[serde(default)]
    pub projection: Projection,
    #[serde(default)]
    pub transport: Transport,
    #[serde(default)]
    pub dsl: Dsl,
    #[serde(default)]
    pub types: Types,
    #[serde(default)]
    pub gate: Gate,
    #[serde(default)]
    pub apply: Apply,
    #[serde(default)]
    pub build: Build,
}

/// `build`：M4 编排产物的落地位置。
#[derive(Debug, Clone, Deserialize)]
pub struct Build {
    /// 二进制相对路径（相对配置文件所在目录）
    #[serde(default = "default_bin")]
    pub bin: String,
    /// 追加 `--aot`。注意：bun 1.5.0 的 `--aot` 隐含 `--check`（编译前做完整类型检查），
    /// 所以只有类型零错时才可能出二进制；`--compile` 本身不检查类型。
    #[serde(default)]
    pub aot: bool,
    /// `check` 阶段的 bundle 产物（纯中间文件）
    #[serde(default = "default_check_out")]
    pub check_out: String,
}

fn default_bin() -> String {
    "out/app".to_string()
}

fn default_check_out() -> String {
    "out/check.js".to_string()
}

impl Default for Build {
    fn default() -> Self {
        Self {
            bin: default_bin(),
            aot: false,
            check_out: default_check_out(),
        }
    }
}

/// `apply`：M3 产物目录与宿主层全局表。
#[derive(Debug, Clone, Deserialize)]
pub struct Apply {
    #[serde(default = "default_out")]
    pub out: String,
    /// 语料里直接调用、但没有 import 的全局（运行时由宿主注入）
    #[serde(default = "default_host_globals")]
    pub host_globals: Vec<String>,
    /// 宿主函数声明文件（相对 corpus.root）。里面每个 `@function` 都成为 `declare global` 的一项，
    /// 参数/返回类型取自 `@param` / `@return`。用于自动覆盖语料的 Rust 宿主函数清单。
    #[serde(default)]
    pub host_decl: Option<String>,
    /// 值型宿主全局：语料里当值用（不在调用位置）的全局名。
    /// 它们同样由宿主注入，但 `_host.ts` 里要声明成变量而不是函数。
    #[serde(default)]
    pub host_values: Vec<String>,
}

impl Default for Apply {
    fn default() -> Self {
        Self {
            out: default_out(),
            host_globals: default_host_globals(),
            host_decl: None,
            host_values: Vec::new(),
        }
    }
}

fn default_out() -> String {
    "out/ts".to_string()
}

fn default_host_globals() -> Vec<String> {
    ["debug", "uuid", "code", "isPreview"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// 业务侧自有类型（不来自 SDL）：按 `AnyObj` 处理、单独计数，M3 生成 interface。
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Types {
    #[serde(default)]
    pub opaque: Vec<String>,
}

/// 返回路由对象的构造器（如 `newRoute`）。命中即得 `Named("Route")`。
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Dsl {
    #[serde(default)]
    pub ctors: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Tool {
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Corpus {
    pub root: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    pub path: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Libs {
    #[serde(default)]
    pub roots: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Projection {
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub roots: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Transport {
    #[serde(default)]
    pub transport_fns: Vec<String>,
    /// JSDoc 里给传输层载荷起的名字（`Graphql`/`Golang`），一律当"任意对象"
    #[serde(default)]
    pub payload_types: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Gate {
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default = "default_bun")]
    pub bun: String,
    #[serde(default)]
    pub allow_builtin: Vec<String>,
    /// 债务基线文件（相对 `jsdoc2ts.toml` 所在目录）。空 = 不做基线比对。
    /// 文件放语料仓，schema 由工具仓定义（`docs/BASELINE.md`）。
    #[serde(default)]
    pub baseline: String,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            mode: default_mode(),
            bun: default_bun(),
            allow_builtin: Vec::new(),
            baseline: String::new(),
        }
    }
}

fn default_mode() -> String {
    "strict".to_string()
}

fn default_bun() -> String {
    "bun".to_string()
}

impl Gate {
    pub fn is_strict(&self) -> bool {
        self.mode == "strict"
    }
}

impl Config {
    /// 从文件读配置；`root` 相对语料仓根（`jsdoc2ts.toml` 所在目录）解析。
    pub fn load(path: &Path) -> Result<(Self, PathBuf), ConfigError> {
        let raw = std::fs::read_to_string(path).map_err(|e| ConfigError::Io(path.into(), e))?;
        let cfg: Config =
            toml::from_str(&raw).map_err(|e| ConfigError::Toml(path.into(), Box::new(e)))?;
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        Ok((cfg, base))
    }

    /// 语料根绝对路径。
    pub fn corpus_root(&self, base: &Path) -> PathBuf {
        base.join(&self.corpus.root)
    }

    /// 别名 → 相对语料根的路径。
    pub fn alias_map(&self) -> &BTreeMap<String, String> {
        &self.alias
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(PathBuf, std::io::Error),
    Toml(PathBuf, Box<toml::de::Error>),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(p, e) => write!(f, "读取配置失败 {}: {e}", p.display()),
            ConfigError::Toml(p, e) => write!(f, "解析配置失败 {}: {e}", p.display()),
        }
    }
}

impl std::error::Error for ConfigError {}
