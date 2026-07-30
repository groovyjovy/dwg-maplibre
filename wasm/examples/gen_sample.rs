//! テスト用サンプル DWG を生成する（mm 単位の簡単な平面図風）
//! 実行: cargo run --example gen_sample -- <出力パス>

use acadrust::document::CadDocument;
use acadrust::entities::{
    Arc, AttributeEntity, Circle, EntityType, Insert, Line, LwPolyline, Text, XLine,
};
use acadrust::entities::lwpolyline::LwVertex;
use acadrust::tables::{BlockRecord, Layer};
use acadrust::types::{Color, Vector3};
use acadrust::DwgWriter;

fn main() -> acadrust::Result<()> {
    let out_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sample.dwg".to_string());

    let mut doc = CadDocument::new();

    // レイヤ
    for (name, color) in [
        ("WALL", Color::Index(1)),   // 赤
        ("DOOR", Color::Index(3)),   // 緑
        ("TEXT", Color::Index(5)),   // 青
        ("FURNITURE", Color::Index(30)), // 橙
    ] {
        let mut layer = Layer::new(name);
        layer.color = color;
        layer.handle = doc.allocate_handle();
        doc.layers.add(layer).ok();
    }

    // 外壁 10m x 6m（mm 単位）: 閉じた LwPolyline
    let mut outline = LwPolyline::new();
    for (x, y) in [(0.0, 0.0), (10000.0, 0.0), (10000.0, 6000.0), (0.0, 6000.0)] {
        outline.vertices.push(LwVertex {
            location: acadrust::types::Vector2::new(x, y),
            bulge: 0.0,
            start_width: 0.0,
            end_width: 0.0,
        });
    }
    outline.is_closed = true;
    outline.common.layer = "WALL".to_string();
    doc.add_entity(EntityType::LwPolyline(outline))?;

    // 間仕切り壁
    let mut wall = Line::from_coords(4000.0, 0.0, 0.0, 4000.0, 3500.0, 0.0);
    wall.common.layer = "WALL".to_string();
    doc.add_entity(EntityType::Line(wall))?;

    // ドア（円弧 + 線）
    let mut door_arc = Arc::new();
    door_arc.center = Vector3::new(4000.0, 4500.0, 0.0);
    door_arc.radius = 900.0;
    door_arc.start_angle = std::f64::consts::FRAC_PI_2;
    door_arc.end_angle = std::f64::consts::PI;
    door_arc.common.layer = "DOOR".to_string();
    doc.add_entity(EntityType::Arc(door_arc))?;
    let mut door_line = Line::from_coords(4000.0, 4500.0, 0.0, 4000.0, 5400.0, 0.0);
    door_line.common.layer = "DOOR".to_string();
    doc.add_entity(EntityType::Line(door_line))?;

    // ブロック定義: テーブル（円 + 正方形）→ Insert で 2 箇所に配置
    let mut record = BlockRecord::new("TABLE");
    record.handle = doc.allocate_handle();
    doc.block_records.add(record).ok();

    let mut table_circle = Circle::new();
    table_circle.center = Vector3::new(0.0, 0.0, 0.0);
    table_circle.radius = 400.0;
    table_circle.common.layer = "0".to_string();
    let mut table_sq = LwPolyline::new();
    for (x, y) in [(-500.0, -500.0), (500.0, -500.0), (500.0, 500.0), (-500.0, 500.0)] {
        table_sq.vertices.push(LwVertex {
            location: acadrust::types::Vector2::new(x, y),
            bulge: 0.0,
            start_width: 0.0,
            end_width: 0.0,
        });
    }
    table_sq.is_closed = true;

    // ブロックにエンティティを登録
    let ch = doc.add_entity(EntityType::Circle(table_circle))?;
    let sh = doc.add_entity(EntityType::LwPolyline(table_sq))?;
    if let Some(rec) = doc.block_records.get_mut("TABLE") {
        rec.entity_handles.push(ch);
        rec.entity_handles.push(sh);
    }

    for (i, (x, y, rot)) in [(2000.0, 2000.0, 0.0), (7500.0, 3000.0, 0.6)]
        .into_iter()
        .enumerate()
    {
        let mut ins = Insert::new("TABLE", Vector3::new(x, y, 0.0));
        ins = ins.with_rotation(rot);
        ins.common.layer = "FURNITURE".to_string();
        // ブロック属性（機器番号タグ）。座標は WCS
        let mut attr =
            AttributeEntity::new("NO".to_string(), format!("T-{:02}", i + 1));
        attr.insertion_point = Vector3::new(x - 300.0, y + 600.0, 0.0);
        attr.height = 200.0;
        attr.common.layer = "TEXT".to_string();
        ins.attributes.push(attr);
        doc.add_entity(EntityType::Insert(ins))?;
    }

    // 未対応エンティティのレポート確認用（XLine = 無限線）
    let xline = XLine::new(Vector3::new(0.0, 3000.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
    doc.add_entity(EntityType::XLine(xline))?;

    // テキスト
    let mut label = Text::new();
    label.value = "リビング LDK 12.5畳".to_string();
    label.insertion_point = Vector3::new(1000.0, 5000.0, 0.0);
    label.height = 300.0;
    label.common.layer = "TEXT".to_string();
    doc.add_entity(EntityType::Text(label))?;

    DwgWriter::write_to_file(&out_path, &doc)?;
    println!("wrote {out_path}");
    Ok(())
}
