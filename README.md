# dwg-maplibre

DWG ファイルをブラウザ上で MapLibre GL JS に重ねて可視化する実験プロジェクト。
[acadrust](https://crates.io/crates/acadrust)（pure Rust の DWG/DXF パーサ）を WASM にコンパイルし、
クライアントサイドだけで DWG を読み込む。

## 構成

```
wasm/   Rust クレート（acadrust + wasm-bindgen）
        DWG バイト列 → 線分・テキスト・点の JSON（座標は図面単位のまま）
web/    Vite + MapLibre のビューア
        単位選択・位置・回転を適用して経緯度に変換し GeoJSON で描画
```

- **エンティティ対応**: LINE / ARC / CIRCLE / (LW)POLYLINE / ELLIPSE / SPLINE /
  HATCH / MTEXT / TEXT / DIMENSION / LEADER / MLINE / MESH 系 /
  INSERT（ブロック参照、ネスト・配列・属性タグ対応）など。
  複合エンティティは acadrust の `explode()` でプリミティブに分解。
- **未対応の可視化**: 描画できなかったエンティティ（IMAGE / 3DSOLID / WIPEOUT /
  XLINE など）は型別に集計して警告として報告。acadrust のパーサ通知
  （未実装セクション・復旧済みエラー）も警告に転送。
- **レイヤ**: 色（ByLayer / ByBlock 解決済み）とレイヤ名を保持。off / frozen レイヤは除外。
- **CRS 非対応**: DWG に座標参照系はないものとし、図面中心を任意の経緯度
  （初期値: 東京駅）に配置する。

## ビューアの機能

- DWG ファイルの選択またはドラッグ＆ドロップで読み込み
- 単位選択（mm / cm / m）— 図面の実寸スケールが変わる
- 図面をドラッグで任意の位置へ移動、Shift+ドラッグで回転
- 経緯度・回転角の数値入力
- レイヤごとの表示/非表示
- テキストは図面上の実寸サイズでズーム連動表示

## ビルドと起動

```sh
# 1. WASM ビルド（wasm-pack が必要）
cd wasm
wasm-pack build --target web --out-dir ../web/src/dwg-parser --release

# 2. ビューア起動
cd ../web
npm install
npm run dev
```

## フォントグリフ（セルフホスト）

`web/public/glyphs/NotoSansJP-Regular/` に Noto Sans CJK JP から生成した
SDF グリフ PBF を同梱している（外部グリフサーバーへの依存なし）。

- 同梱しているのは非 CJK + CJK 記号・かな + 半角全角形のレンジのみ（約 1.4MB）。
  漢字・かなは MapLibre の `localIdeographFontFamily`（デフォルト有効）で
  ブラウザ内ローカル生成されるため、フルセット（約 33MB）は不要。
- 再生成する場合:

```sh
cargo install build_pbf_glyphs
build_pbf_glyphs <フォントの入ったディレクトリ> <出力先>
```

フォントは OFL ライセンスの
[Noto Sans CJK JP](https://github.com/notofonts/noto-cjk)（再配布可）。

## テスト用サンプル DWG の生成

```sh
cd wasm
cargo run --example gen_sample -- ../web-sample.dwg   # mm 単位の 10m×6m 平面図風
cargo run --example check_extract -- ../web-sample.dwg # 抽出結果のサマリ確認
```

## 既知の制限

- RasterImage（貼り付け画像）・Wipeout・3D ソリッド・Table・Underlay・Xref は
  未対応（読み込み時に型別件数を警告表示）
- OCS（extrusion）は法線 z ≈ -1 のミラーのみ対応（一般の傾いた法線は未対応）
- 線種（破線など）・線幅は未反映
- MTEXT の書式（改行・インライン書式）は acadrust の explode に依存
- 経緯度変換は局所等距離近似（図面が数 km を超えると歪みが出る）
