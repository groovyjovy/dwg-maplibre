//! DWG ファイルを読み、抽出結果のサマリを表示する
//! 実行: cargo run --example check_extract -- <dwgパス>

fn main() {
    let path = std::env::args().nth(1).expect("usage: check_extract <dwg>");
    let bytes = std::fs::read(&path).expect("read failed");
    let json = dwg_parser::parse_dwg_to_json(&bytes).expect("parse failed");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    println!("entity_count: {}", v["entity_count"]);
    println!("lines: {}", v["lines"].as_array().unwrap().len());
    println!("texts: {}", v["texts"].as_array().unwrap().len());
    println!("points: {}", v["points"].as_array().unwrap().len());
    println!("layers: {}", v["layers"]);
    println!("bounds: {}", v["bounds"]);
    println!("warnings: {}", v["warnings"]);
    if let Some(t) = v["texts"].as_array().unwrap().first() {
        println!("first text: {}", t);
    }
    if let Some(l) = v["lines"].as_array().unwrap().first() {
        println!("first line layer={} color={} pts={}",
            l["layer"], l["color"], l["coords"].as_array().unwrap().len());
    }
}
