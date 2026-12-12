//! 生成主题包 schema 与随包分发的示例主题。
//!
//! 运行：`cargo run -p guyu-ui --example theme_schema`
//! 产物：
//! - `crates/ui/theme.schema.json`：主题包 JSON Schema，供编辑器校验与补全；
//! - `themes/night.json`、`themes/paper.json`：两套官方主题包，同时作为模板。

use std::{fs, path::PathBuf};

use guyu_ui::GuyuTheme;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_dir = crate_dir
        .parent()
        .and_then(|path| path.parent())
        .expect("crates/ui 的上两级是仓库根目录");

    let schema_path = crate_dir.join("theme.schema.json");
    let mut schema = GuyuTheme::schema();
    schema["$id"] = serde_json::json!("https://guyu.liujixiang.me/schema/theme.json");
    schema["title"] = serde_json::json!("谷雨主题包");
    schema["description"] = serde_json::json!(
        "控制台主题包：只覆盖视觉令牌，不改动组件结构与宿主契约。改动的字段会被合并到默认主题上。"
    );
    fs::write(&schema_path, serde_json::to_string_pretty(&schema)?)?;

    let themes_dir = workspace_dir.join("themes");
    fs::create_dir_all(&themes_dir)?;
    for (name, theme) in [("night", GuyuTheme::dark()), ("paper", GuyuTheme::paper())] {
        let path = themes_dir.join(format!("{name}.json"));
        fs::write(&path, format!("{}\n", theme.to_json()?))?;
        println!("写入 {}", path.display());
    }

    println!("写入 {}", schema_path.display());
    Ok(())
}
