//! DWG → 描画プリミティブ抽出（MapLibre 可視化用）
//!
//! DWG バイト列を acadrust でパースし、モデル空間のエンティティを
//! 折れ線・テキスト・点に落とした JSON を返す。座標は図面単位のまま。
//! 経緯度への変換（単位・配置）は JS 側で行う。

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use acadrust::entities::{AttributeEntity, EntityType, Insert, Text};
use acadrust::io::dwg::DwgReader;
use acadrust::types::{Color, Vector3};
use serde::Serialize;
use wasm_bindgen::prelude::*;

const MAX_BLOCK_DEPTH: usize = 8;
/// 全円あたりのテッセレーション分割数
const CIRCLE_SEGMENTS: f64 = 64.0;

#[derive(Serialize)]
struct Output {
    lines: Vec<LineFeature>,
    texts: Vec<TextFeature>,
    points: Vec<PointFeature>,
    /// [minx, miny, maxx, maxy]（図面単位）
    bounds: [f64; 4],
    layers: Vec<String>,
    entity_count: usize,
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct LineFeature {
    layer: String,
    color: String,
    coords: Vec<[f64; 2]>,
}

#[derive(Serialize)]
struct TextFeature {
    layer: String,
    color: String,
    text: String,
    at: [f64; 2],
    /// テキスト高さ（図面単位）
    height: f64,
    /// 反時計回りの回転角（度）
    rotation: f64,
}

#[derive(Serialize)]
struct PointFeature {
    layer: String,
    color: String,
    at: [f64; 2],
}

/// 2D アフィン変換: p' = M*p + t
#[derive(Clone, Copy)]
struct Xf {
    m: [[f64; 2]; 2],
    t: [f64; 2],
}

impl Xf {
    const IDENTITY: Xf = Xf {
        m: [[1.0, 0.0], [0.0, 1.0]],
        t: [0.0, 0.0],
    };

    fn apply(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.m[0][0] * x + self.m[0][1] * y + self.t[0],
            self.m[1][0] * x + self.m[1][1] * y + self.t[1],
        ]
    }

    /// self ∘ other（other を先に適用）
    fn compose(&self, other: &Xf) -> Xf {
        let a = &self.m;
        let b = &other.m;
        Xf {
            m: [
                [
                    a[0][0] * b[0][0] + a[0][1] * b[1][0],
                    a[0][0] * b[0][1] + a[0][1] * b[1][1],
                ],
                [
                    a[1][0] * b[0][0] + a[1][1] * b[1][0],
                    a[1][0] * b[0][1] + a[1][1] * b[1][1],
                ],
            ],
            t: self.apply(other.t[0], other.t[1]),
        }
    }

    /// この変換が x 軸方向ベクトルに与える回転角（ラジアン、CCW）
    fn rotation(&self) -> f64 {
        self.m[1][0].atan2(self.m[0][0])
    }

    /// 平均スケール（テキスト高さ用）
    fn avg_scale(&self) -> f64 {
        let sx = (self.m[0][0].powi(2) + self.m[1][0].powi(2)).sqrt();
        let sy = (self.m[0][1].powi(2) + self.m[1][1].powi(2)).sqrt();
        (sx + sy) * 0.5
    }
}

struct Extractor<'a> {
    doc: &'a acadrust::document::CadDocument,
    layer_colors: HashMap<String, (u8, u8, u8)>,
    hidden_layers: HashSet<String>,
    out: Output,
    layer_set: HashSet<String>,
    /// 未対応で描画されなかったエンティティの型別カウント
    skipped: HashMap<&'static str, usize>,
}

/// エンティティ型の表示名（未対応レポート用）
fn type_name(ent: &EntityType) -> &'static str {
    match ent {
        EntityType::Point(_) => "POINT",
        EntityType::Line(_) => "LINE",
        EntityType::Circle(_) => "CIRCLE",
        EntityType::Arc(_) => "ARC",
        EntityType::Ellipse(_) => "ELLIPSE",
        EntityType::Polyline(_) => "POLYLINE",
        EntityType::Polyline2D(_) => "POLYLINE2D",
        EntityType::Polyline3D(_) => "POLYLINE3D",
        EntityType::LwPolyline(_) => "LWPOLYLINE",
        EntityType::Text(_) => "TEXT",
        EntityType::MText(_) => "MTEXT",
        EntityType::Spline(_) => "SPLINE",
        EntityType::Helix(_) => "HELIX",
        EntityType::Dimension(_) => "DIMENSION",
        EntityType::Hatch(_) => "HATCH",
        EntityType::Solid(_) => "SOLID",
        EntityType::Face3D(_) => "3DFACE",
        EntityType::Insert(_) => "INSERT",
        EntityType::Block(_) => "BLOCK",
        EntityType::BlockEnd(_) => "ENDBLK",
        EntityType::Ray(_) => "RAY",
        EntityType::XLine(_) => "XLINE",
        EntityType::Viewport(_) => "VIEWPORT",
        EntityType::AttributeDefinition(_) => "ATTDEF",
        EntityType::AttributeEntity(_) => "ATTRIB",
        EntityType::Leader(_) => "LEADER",
        EntityType::MultiLeader(_) => "MULTILEADER",
        EntityType::MLine(_) => "MLINE",
        EntityType::Mesh(_) => "MESH",
        EntityType::RasterImage(_) => "IMAGE",
        EntityType::Solid3D(_) => "3DSOLID",
        EntityType::Region(_) => "REGION",
        EntityType::Body(_) => "BODY",
        EntityType::Surface(_) => "SURFACE",
        EntityType::Table(_) => "TABLE",
        EntityType::Tolerance(_) => "TOLERANCE",
        EntityType::PolyfaceMesh(_) => "POLYFACEMESH",
        EntityType::Wipeout(_) => "WIPEOUT",
        EntityType::Shape(_) => "SHAPE",
        EntityType::Underlay(_) => "UNDERLAY",
        EntityType::Seqend(_) => "SEQEND",
        EntityType::Ole2Frame(_) => "OLE2FRAME",
        EntityType::PolygonMesh(_) => "POLYGONMESH",
        EntityType::Unknown(_) => "UNKNOWN",
    }
}

fn css_color(rgb: (u8, u8, u8)) -> String {
    // ACI 7（白）は白背景の地図上で見えないため濃灰にする
    if rgb == (255, 255, 255) {
        return "#333333".to_string();
    }
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

impl<'a> Extractor<'a> {
    fn new(doc: &'a acadrust::document::CadDocument) -> Self {
        let mut layer_colors = HashMap::new();
        let mut hidden_layers = HashSet::new();
        for layer in doc.layers.iter() {
            let rgb = layer.color.rgb().unwrap_or((255, 255, 255));
            layer_colors.insert(layer.name.clone(), rgb);
            if layer.flags.frozen || layer.flags.off {
                hidden_layers.insert(layer.name.clone());
            }
        }
        Extractor {
            doc,
            layer_colors,
            hidden_layers,
            out: Output {
                lines: Vec::new(),
                texts: Vec::new(),
                points: Vec::new(),
                bounds: [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
                layers: Vec::new(),
                entity_count: 0,
                warnings: Vec::new(),
            },
            layer_set: HashSet::new(),
            skipped: HashMap::new(),
        }
    }

    /// ブロック内のレイヤ "0" は Insert 側のレイヤを継承する（CAD の慣例）
    fn effective_layer(&self, layer: &str, ctx_layer: Option<&str>) -> String {
        match ctx_layer {
            Some(parent) if layer == "0" => parent.to_string(),
            _ => layer.to_string(),
        }
    }

    fn effective_color(
        &self,
        color: &Color,
        layer: &str,
        ctx_color: Option<(u8, u8, u8)>,
    ) -> (u8, u8, u8) {
        match color {
            Color::ByLayer => self
                .layer_colors
                .get(layer)
                .copied()
                .unwrap_or((255, 255, 255)),
            Color::ByBlock => ctx_color.unwrap_or((255, 255, 255)),
            other => other.rgb().unwrap_or((255, 255, 255)),
        }
    }

    fn grow_bounds(&mut self, p: [f64; 2]) {
        if !p[0].is_finite() || !p[1].is_finite() {
            return;
        }
        self.out.bounds[0] = self.out.bounds[0].min(p[0]);
        self.out.bounds[1] = self.out.bounds[1].min(p[1]);
        self.out.bounds[2] = self.out.bounds[2].max(p[0]);
        self.out.bounds[3] = self.out.bounds[3].max(p[1]);
    }

    fn push_line(&mut self, layer: String, rgb: (u8, u8, u8), coords: Vec<[f64; 2]>) {
        if coords.len() < 2 {
            return;
        }
        for &p in &coords {
            self.grow_bounds(p);
        }
        self.layer_set.insert(layer.clone());
        self.out.lines.push(LineFeature {
            layer,
            color: css_color(rgb),
            coords,
        });
    }

    /// エンティティを再帰的に展開して出力へ追加する。
    /// `xf` は Insert 由来の累積変換、`ctx` は (親レイヤ, 親色)。
    fn emit(
        &mut self,
        ent: &EntityType,
        xf: &Xf,
        ctx: Option<(&str, (u8, u8, u8))>,
        depth: usize,
    ) {
        let common = ent.common();
        if common.invisible {
            return;
        }
        let layer = self.effective_layer(&common.layer, ctx.map(|c| c.0));
        if self.hidden_layers.contains(&layer) {
            return;
        }
        let rgb = self.effective_color(&common.color, &layer, ctx.map(|c| c.1));

        match ent {
            EntityType::Line(l) => {
                let a = xf.apply(l.start.x, l.start.y);
                let b = xf.apply(l.end.x, l.end.y);
                self.push_line(layer, rgb, vec![a, b]);
            }
            EntityType::Arc(a) => {
                let coords = tessellate_arc(
                    a.center,
                    a.radius,
                    a.start_angle,
                    a.end_angle,
                    a.normal,
                    xf,
                );
                self.push_line(layer, rgb, coords);
            }
            EntityType::Point(p) => {
                let at = xf.apply(p.location.x, p.location.y);
                self.grow_bounds(at);
                self.layer_set.insert(layer.clone());
                self.out.points.push(PointFeature {
                    layer,
                    color: css_color(rgb),
                    at,
                });
            }
            EntityType::Text(t) => self.emit_text(t, &layer, rgb, xf),
            EntityType::Insert(ins) => {
                if depth < MAX_BLOCK_DEPTH {
                    self.emit_insert(ins, &layer, rgb, xf, depth);
                }
            }
            // ブロック属性（部屋名タグ・機器番号など）は文字として描画
            EntityType::AttributeEntity(a) => self.emit_attribute(a, &layer, rgb, xf),
            // 構造マーカー・定義テンプレートは描画対象外（正常なスキップ）
            EntityType::Viewport(_)
            | EntityType::Block(_)
            | EntityType::BlockEnd(_)
            | EntityType::Seqend(_)
            | EntityType::AttributeDefinition(_) => {}
            // 無限線・未知エンティティは未対応としてカウント
            EntityType::Ray(_) | EntityType::XLine(_) | EntityType::Unknown(_) => {
                *self.skipped.entry(type_name(ent)).or_insert(0) += 1;
            }
            // それ以外（ポリライン・円・楕円・スプライン・ハッチ・寸法など）は
            // explode でプリミティブに分解して再帰。
            // explode が空を返す型（画像・3Dソリッド・表など）は未対応としてカウント
            other => {
                let children = other.explode();
                if children.is_empty() {
                    *self.skipped.entry(type_name(ent)).or_insert(0) += 1;
                } else {
                    for child in children {
                        self.emit(&child, xf, Some((&layer, rgb)), depth + 1);
                    }
                }
            }
        }
    }

    fn emit_text(&mut self, t: &Text, layer: &str, rgb: (u8, u8, u8), xf: &Xf) {
        let value = t.value.trim();
        if value.is_empty() {
            return;
        }
        let base = t.alignment_point.unwrap_or(t.insertion_point);
        let at = xf.apply(base.x, base.y);
        self.grow_bounds(at);
        self.layer_set.insert(layer.to_string());
        let rotation_rad = t.rotation + xf.rotation();
        self.out.texts.push(TextFeature {
            layer: layer.to_string(),
            color: css_color(rgb),
            text: value.to_string(),
            at,
            height: t.height * xf.avg_scale(),
            rotation: rotation_rad.to_degrees(),
        });
    }

    /// ブロック属性を文字として描画する。座標は Insert と同じ空間（WCS）に
    /// 格納されているため、Insert のローカル変換は掛けず親の xf のみ適用する。
    fn emit_attribute(&mut self, a: &AttributeEntity, layer: &str, rgb: (u8, u8, u8), xf: &Xf) {
        if a.flags.invisible {
            return;
        }
        let value = a.value.trim();
        if value.is_empty() {
            return;
        }
        // 位置合わせ点が設定されていればそちらを優先（中央揃え等）
        let ap = a.alignment_point;
        let base = if ap.x != 0.0 || ap.y != 0.0 {
            ap
        } else {
            a.insertion_point
        };
        let at = xf.apply(base.x, base.y);
        self.grow_bounds(at);
        self.layer_set.insert(layer.to_string());
        let rotation_rad = a.rotation + xf.rotation();
        self.out.texts.push(TextFeature {
            layer: layer.to_string(),
            color: css_color(rgb),
            text: value.to_string(),
            at,
            height: a.height * xf.avg_scale(),
            rotation: rotation_rad.to_degrees(),
        });
    }

    fn emit_insert(
        &mut self,
        ins: &Insert,
        layer: &str,
        rgb: (u8, u8, u8),
        xf: &Xf,
        depth: usize,
    ) {
        let Some(record) = self.doc.block_records.get(&ins.block_name) else {
            self.out
                .warnings
                .push(format!("ブロック '{}' が見つかりません", ins.block_name));
            return;
        };
        // ローカル変換: scale → rotate → (Z反転ミラー) → translate
        let (sx, sy) = (ins.x_scale(), ins.y_scale());
        let (c, s) = (ins.rotation.cos(), ins.rotation.sin());
        let mirror = if ins.normal.z < -0.5 { -1.0 } else { 1.0 };
        let local = Xf {
            m: [
                [mirror * c * sx, mirror * (-s) * sy],
                [s * sx, c * sy],
            ],
            t: [mirror * ins.insert_point.x, ins.insert_point.y],
        };
        let handles = record.entity_handles.clone();

        // Insert に付属する属性（タグ文字）を描画する
        for attr in &ins.attributes {
            if attr.common.invisible {
                continue;
            }
            let a_layer = self.effective_layer(&attr.common.layer, Some(layer));
            if self.hidden_layers.contains(&a_layer) {
                continue;
            }
            let a_rgb = self.effective_color(&attr.common.color, &a_layer, Some(rgb));
            self.emit_attribute(attr, &a_layer, a_rgb, xf);
        }

        let cols = ins.column_count.max(1) as usize;
        let rows = ins.row_count.max(1) as usize;
        for row in 0..rows {
            for col in 0..cols {
                let offset = Xf {
                    m: [[1.0, 0.0], [0.0, 1.0]],
                    t: [
                        col as f64 * ins.column_spacing,
                        row as f64 * ins.row_spacing,
                    ],
                };
                let combined = xf.compose(&local).compose(&offset);
                for h in &handles {
                    if let Some(child) = self.doc.get_entity(*h) {
                        // ドキュメントから借用中の再帰なので clone して所有する
                        let child = child.clone();
                        self.emit(&child, &combined, Some((layer, rgb)), depth + 1);
                    }
                }
            }
        }
    }
}

/// 円弧を折れ線に分割する。OCS 法線 z≈-1 のミラーにも対応。
fn tessellate_arc(
    center: Vector3,
    radius: f64,
    start_angle: f64,
    end_angle: f64,
    normal: Vector3,
    xf: &Xf,
) -> Vec<[f64; 2]> {
    if !(radius.is_finite() && radius > 0.0) {
        return Vec::new();
    }
    let mut end = end_angle;
    if end <= start_angle + 1e-12 {
        end += std::f64::consts::TAU;
    }
    let span = end - start_angle;
    let n = ((span / std::f64::consts::TAU * CIRCLE_SEGMENTS).ceil() as usize).max(4);
    let mirror = if normal.z < -0.5 { -1.0 } else { 1.0 };
    (0..=n)
        .map(|i| {
            let theta = start_angle + span * (i as f64) / (n as f64);
            let x = mirror * (center.x + radius * theta.cos());
            let y = center.y + radius * theta.sin();
            xf.apply(x, y)
        })
        .collect()
}

fn extract(doc: &acadrust::document::CadDocument) -> Output {
    let mut ex = Extractor::new(doc);

    // モデル空間以外（ブロック定義・ペーパー空間）が所有するエンティティを除外する
    let ms_handle = doc.header.model_space_block_handle;
    let mut excluded = HashSet::new();
    for record in doc.block_records.iter() {
        if record.handle == ms_handle {
            continue;
        }
        for h in &record.entity_handles {
            excluded.insert(*h);
        }
    }

    let entities: Vec<EntityType> = doc
        .entities()
        .filter(|e| !excluded.contains(&e.common().handle))
        .cloned()
        .collect();
    ex.out.entity_count = entities.len();

    for ent in &entities {
        ex.emit(ent, &Xf::IDENTITY, None, 0);
    }

    let mut layers: Vec<String> = ex.layer_set.iter().cloned().collect();
    layers.sort();
    ex.out.layers = layers;

    // 未対応エンティティのレポート
    let mut skipped: Vec<(&str, usize)> = ex.skipped.iter().map(|(k, v)| (*k, *v)).collect();
    skipped.sort();
    for (name, count) in skipped {
        ex.out
            .warnings
            .push(format!("未対応エンティティ {name} ×{count}（描画されません）"));
    }
    if ex.out.lines.is_empty() && ex.out.texts.is_empty() && ex.out.points.is_empty() {
        ex.out.bounds = [0.0, 0.0, 0.0, 0.0];
    }
    ex.out
}

/// DWG バイト列をパースし、描画プリミティブの JSON 文字列を返す（非 WASM 用）。
pub fn parse_dwg_to_json(bytes: &[u8]) -> Result<String, String> {
    let cursor = Cursor::new(bytes.to_vec());
    let mut reader = DwgReader::from_stream(cursor);
    reader.options.failsafe = true;
    let doc = reader
        .read()
        .map_err(|e| format!("DWG の読み込みに失敗しました: {e}"))?;
    let mut out = extract(&doc);

    // acadrust が読み取り中に検出した問題（未実装セクション・復旧済みエラーなど）を転送。
    // Warning タイプは進行ログ的なノイズが多いため除外し、
    // 同一メッセージは件数に集約、種類数に上限を設ける
    use acadrust::notification::NotificationType;
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for n in reader.notifications.iter().chain(doc.notifications.iter()) {
        if matches!(n.notification_type, NotificationType::Warning) {
            continue;
        }
        let key = format!("{}: {}", n.notification_type, n.message);
        *counts.entry(key).or_insert(0) += 1;
    }
    const MAX_NOTES: usize = 20;
    let total_kinds = counts.len();
    for (i, (msg, count)) in counts.into_iter().enumerate() {
        if i >= MAX_NOTES {
            out.warnings
                .push(format!("…他 {} 種類のパーサ通知", total_kinds - MAX_NOTES));
            break;
        }
        if count > 1 {
            out.warnings.push(format!("{msg} ×{count}"));
        } else {
            out.warnings.push(msg);
        }
    }

    serde_json::to_string(&out).map_err(|e| format!("JSON 変換エラー: {e}"))
}

/// DWG バイト列をパースし、描画プリミティブの JSON 文字列を返す。
#[wasm_bindgen]
pub fn parse_dwg(bytes: &[u8]) -> Result<String, JsError> {
    console_error_panic_hook::set_once();
    parse_dwg_to_json(bytes).map_err(|e| JsError::new(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use acadrust::document::CadDocument;
    use acadrust::entities::{Circle, Line};

    #[test]
    fn extract_basic_document() {
        let mut doc = CadDocument::new();
        doc.add_entity(EntityType::Line(Line::from_coords(
            0.0, 0.0, 0.0, 100.0, 50.0, 0.0,
        )))
        .unwrap();
        let mut circle = Circle::new();
        circle.center = Vector3::new(50.0, 25.0, 0.0);
        circle.radius = 10.0;
        doc.add_entity(EntityType::Circle(circle)).unwrap();

        let out = extract(&doc);
        assert_eq!(out.lines.len(), 2, "line + tessellated circle");
        assert!(out.bounds[2] >= 100.0);
    }
}
