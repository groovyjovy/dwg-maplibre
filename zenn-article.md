---
title: "Rust製DWGパーサーをWASM化して、ブラウザだけでDWGをMapLibreに重ねる"
emoji: "🗺️"
type: "tech"
topics: ["rust", "wasm", "maplibre", "gis", "dwg"]
published: false
---

<!-- 画像はリポジトリの zenn-images/ に置いてあります。Zenn公開時に /images/ 配下へ移すかアップロードしてパスを差し替えてください -->

CADの図面ファイル（DWG）を、変換サーバーなし・ブラウザだけでMapLibre GL JSの地図に重ねるビューアを作りました。

![DWGビューアのスクリーンショット。地理院タイルの上に平面図が描画されている](/images/dwg-maplibre/viewer-mm.png)
*mm単位の平面図（10m×6m）を東京駅付近に配置したところ*

デモとコードはこちらです。

https://groovyjovy.github.io/dwg-maplibre/

https://github.com/groovyjovy/dwg-maplibre

「DXFをGDALで変換して地図に載せる」話はときどき見かけますが、**DWGを直接、しかもブラウザ内でパースする**構成はあまり前例がないと思うので、実装の勘所とハマりどころを書いておきます。

## なぜ今までできなかったのか

DWGはAutodeskの非公開バイナリ仕様で、読むための現実的な選択肢が長らく限られていました。

| 選択肢 | 難点 |
| ---- | ---- |
| ODA (Open Design Alliance) SDK | 商用ライセンスが高額 |
| LibreDWG | GPL-3.0 なので組み込み先を選ぶ |
| クラウド変換API (Autodesk APS など) | 図面をサーバーに送る必要がある |
| 一旦DXFに変換してもらう | 「DWGしかない」現場では詰む |

ここに2025年頃から [acadrust](https://github.com/hakanaktt/acadrust) という選択肢が加わりました。**pure RustでDWG (R13〜R2018) を読み書きできる、MPL-2.0のライブラリ**です。pure Rustということは `wasm32-unknown-unknown` にコンパイルできるということで、つまり——

- 変換サーバー不要。図面は**ユーザーのブラウザから一歩も外に出ない**
- GitHub Pagesのような静的ホスティングだけで完結する

機密性の高い図面を扱うCAD業界的に、「サーバーに送らない」はそれだけで価値があります。

## 全体構成

```mermaid
graph LR
    A[DWGファイル] -->|File API| B[WASM<br/>acadrust]
    B -->|線分・文字・点のJSON<br/>座標は図面単位のまま| C[JS]
    C -->|単位換算 + 配置 + 回転| D[GeoJSON]
    D --> E[MapLibre GL JS]
```

役割分担はシンプルで、**Rust側は「図面単位のままプリミティブに分解する」ことだけ**をやり、経緯度への変換はJS側に寄せています。単位（mm/m）の切り替えや図面の移動・回転のたびにWASMを呼び直したくないためです。

## Rust側: explode() に寄りかかる

DWGには41種類ものエンティティ（LINE, ARC, LWPOLYLINE, SPLINE, HATCH, DIMENSION...）があり、全部真面目に実装すると大変です。幸いacadrustには `EntityType::explode()` という、複合エンティティをプリミティブ（Line / Arc / Text など）に分解してくれるメソッドがあるので、**「基本図形だけ自前処理して、残りはexplodeして再帰」**という戦略が取れます。

```rust:wasm/src/lib.rs（抜粋）
match ent {
    EntityType::Line(l) => { /* 線分をそのまま出力 */ }
    EntityType::Arc(a) => { /* 折れ線にテッセレーション */ }
    EntityType::Text(t) => { /* 文字として出力 */ }
    EntityType::Insert(ins) => { /* ブロック参照を再帰展開（後述） */ }
    // ポリライン・円・楕円・スプライン・ハッチ・寸法などは
    // explode でプリミティブに分解して再帰
    other => {
        for child in other.explode() {
            self.emit(&child, xf, Some((&layer, rgb)), depth + 1);
        }
    }
}
```

WASMへの入力はバイト列なので、`Cursor` で包めばファイルAPIと同じように読めます。

```rust
let cursor = Cursor::new(bytes.to_vec());
let mut reader = DwgReader::from_stream(cursor);
reader.options.failsafe = true; // 壊れた図面でも読める範囲で返す
let doc = reader.read()?;
```

### 一番面倒なのはINSERT（ブロック参照）

実際の図面は「ドア」「柱」のような部品をブロック定義して使い回すので、INSERTを展開しないと画面がスカスカになります。やることは：

1. ブロック名から `BlockRecord` を引き、所属エンティティを取得
2. 挿入点・スケール・回転からアフィン変換を合成し、再帰的に展開（ネスト対応）
3. CADの慣例に従った継承処理

3のCAD慣例が曲者で、知らないと「色がおかしい」「レイヤ切り替えが効かない」となります。

- ブロック内で**レイヤ`"0"`** に描かれた図形は、INSERT側のレイヤを継承する
- 色が **ByBlock** の図形はINSERT側の色、**ByLayer** の図形は（継承後の）レイヤの色になる

```rust
// ブロック内のレイヤ "0" は Insert 側のレイヤを継承する（CAD の慣例）
fn effective_layer(&self, layer: &str, ctx_layer: Option<&str>) -> String {
    match ctx_layer {
        Some(parent) if layer == "0" => parent.to_string(),
        _ => layer.to_string(),
    }
}
```

## WASMビルドのハマりどころ: getrandom 0.3

`wasm-pack build` は最初こう言って落ちます。

```
error: could not compile `getrandom` (lib) due to 1 previous error
```

acadrustが依存する `ahash` 経由で `getrandom 0.3` が入ってくるのですが、getrandom 0.3はWASM向けのバックエンドを**明示的に**指定しないとコンパイルできません（0.2時代の `features = ["js"]` から仕様が変わっています）。

```toml:wasm/Cargo.toml
[target.'cfg(target_arch = "wasm32")'.dependencies]
getrandom = { version = "0.3", features = ["wasm_js"] }
```

```toml:wasm/.cargo/config.toml
[target.wasm32-unknown-unknown]
rustflags = ['--cfg', 'getrandom_backend="wasm_js"']
```

featureとrustflagsの**両方**が必要です。Rust製ライブラリをWASM化するときの定番のハマりどころなので、覚えておくと他でも役立ちます。

## 地図側: CRSがない図面をどこに置くか

ここがこのテーマ固有の面白い問題です。DWGのモデル空間座標はただの数値で、**座標参照系（CRS）も単位すら持っていません**。「原点から (10000, 6000)」と言われても、それが10m先なのか10km先なのかはファイルからは分かりません。

そこで割り切って、こういうUIにしました。

- **単位はユーザーが選ぶ**（mm / cm / m）— 建築図面はmm、土木はmが多い
- 図面の中心を**任意のアンカー地点**（初期値: 東京駅）に置く
- 図面そのものをドラッグで移動、Shift+ドラッグで回転させて目視で位置合わせ

![m単位に切り替えて回転させた図面](/images/dwg-maplibre/viewer-m-rotated.png)
*同じ図面をm単位（10km×6km）として解釈し、20°回転させたところ*

変換は図面中心を接点とする局所平面近似です。

```js:web/src/main.js（抜粋）
function makeProjector(bounds, unitMeters) {
  const cx = (bounds[0] + bounds[2]) / 2;
  const cy = (bounds[1] + bounds[3]) / 2;
  const mPerLon = 111320 * Math.cos((anchor.lat * Math.PI) / 180);
  const rad = (rotationDeg * Math.PI) / 180;
  const cos = Math.cos(rad), sin = Math.sin(rad);
  return ([x, y]) => {
    const dx = (x - cx) * unitMeters;
    const dy = (y - cy) * unitMeters;
    // 回転はメートル空間で適用してから度に変換する（形状が歪まない）
    const rx = dx * cos - dy * sin;
    const ry = dx * sin + dy * cos;
    return [anchor.lng + rx / mPerLon, anchor.lat + ry / 110574];
  };
}
```

:::details 球面・Webメルカトルを無視して大丈夫なのか
厳密には考慮していません。ただしWebメルカトルは**正角図法**（局所的に形と縦横比が保たれる）なので、図面もベースマップも同じ倍率で一緒に拡大されます。「図面上の10mの壁」と「地理院タイル上の10mの建物」は画面上で同じ長さになり、スケールバーとも整合します。

誤差としては、換算係数を簡略定数にしている分の系統誤差が約0.1〜0.3%、cos φ を図面中心で固定している分が南北10kmの図面で約0.06%。建物・敷地スケールなら線の太さ以下です。数十kmスパンの図面や測量座標（JGD2011平面直角座標系）を持つ図面を正確に扱いたければ、proj4jsで `EPSG:6677` などの逆投影をかけるモードを足すのが正道だと思います。
:::

### 図面ドラッグの実装

MapLibreのレイヤスコープイベントで `e.preventDefault()` すると地図のパンを抑止できるので、「地図は動かさず図面だけ動かす」が素直に書けます。1.4pxの線は掴みにくいので、太さ12pxの透明な当たり判定レイヤを重ねるのがコツです。

```js
map.addLayer({
  id: "dwg-lines-hit",
  type: "line",
  source: "dwg-lines",
  paint: { "line-color": "#000", "line-opacity": 0, "line-width": 12 },
});

map.on("mousedown", "dwg-lines-hit", (e) => {
  e.preventDefault(); // 地図のパンを抑止して図面だけ動かす
  // 以降 mousemove でアンカーを更新して setData
});
```

### 文字を「図面上の実寸」で表示する

CADの文字には高さ（例: 300mm）があるので、ズームに合わせて実寸で表示したい。`text-size` に指数補間の式を入れると、ズーム0と24の2点を base 2 の指数補間で結ぶだけで全ズームで正確な実寸になります（メートル/ピクセルが `2^zoom` に反比例するため）。

```js
// MapLibre GL はズーム0で世界が512px。よく見る 156543.03（256px前提）の半分
const k = 1 / (78271.51696 * Math.cos((anchor.lat * Math.PI) / 180));
"text-size": [
  "interpolate", ["exponential", 2], ["zoom"],
  0,  ["*", ["get", "hm"], k],          // hm: 文字高さ（m）
  24, ["*", ["get", "hm"], k * 2 ** 24],
],
```

:::message alert
定数に注意。Web地図の解説によく出てくる「ズーム0の赤道で 156543.03392 m/px」は**256pxタイル1枚=世界**という古典Web地図（Google/Leaflet）の定義です。MapLibre GL（Mapbox GL系）は**ズーム0で世界が512px**なので、m/pxはその半分の `78271.51696` を使います。最初156543で実装してしまい、文字が半分のサイズで描画されていました。`map.project()` で既知距離を投影して実測すると一発で検証できます。
:::

## 日本語ラベル問題: グリフ33MBをどう削るか

MapLibreのラベルはブラウザのフォントではなく、SDF化されたグリフ（PBF）をグリフサーバーから取得して描画します。最初はGeoloniaの無料グリフサーバーを使っていましたが、外部依存を消したくてセルフホストに切り替えました。

[build_pbf_glyphs](https://github.com/stadiamaps/build_pbf_glyphs) でNoto Sans CJK JPを変換すると、42,220グリフ・**33MB**のPBF群が出てきます。これを全部リポジトリに入れるのは嫌だなと思ったら、抜け道がありました。

MapLibreの `localIdeographFontFamily`（**デフォルト有効**）は、漢字・かな・ハングルをグリフサーバーに行かずブラウザ内でローカル生成します。つまり重いCJKレンジのPBFは**そもそもフェッチされない**。実際に必要なのは英数字・記号・全角形などのレンジだけで、**33MB → 1.4MB** になりました。

```js
glyphs: `${location.origin}${import.meta.env.BASE_URL}glyphs/{fontstack}/{range}.pbf`,
```

:::message
`localIdeographFontFamily` で描かれる漢字はシステムフォントなので、グリフフォントと見た目が微妙に混ざります。地図ラベル用途では実質気になりませんが、気になる場合はフルセットを同梱してこの機能をオフにする選択もあります。
:::

## GitHub Pagesで完結させる

サーバー処理がゼロなので、デプロイはGitHub ActionsでWASMとViteをビルドしてPagesに置くだけです。`vite build --base=/リポジトリ名/` とすればプロジェクトページのサブパス配信にも対応できます。ビルドは初回でも2分弱でした。

```yaml:.github/workflows/deploy.yml（抜粋）
- name: Build WASM
  working-directory: wasm
  run: wasm-pack build --target web --out-dir ../web/src/dwg-parser --release

- name: Build web
  working-directory: web
  run: |
    npm ci
    npx vite build --base=/dwg-maplibre/
```

外部依存は地理院タイル（出典明記で利用可）だけになりました。

## ライセンスの話

商用でこの構成を使えるかも整理しておきます。

- **acadrust (MPL-2.0)**: 弱いコピーレフトで、効力は**ファイル単位**。未改変で依存として使う限り、自分のコードの公開義務はありません。WASMに静的リンクしてもOK。acadrust自体を改変した場合のみ、その改変ファイルの公開義務が生じます
- **MapLibre GL JS (BSD-3-Clause)** / **Noto Sans CJK JP (OFL)**: 表記を残せば問題なし
- **地理院タイル**: 出典明記で商用利用可。ただしSLAはないので、プロダクションでは自前ホスティング等も検討を

なお「DWG」はAutodeskの商標なので、製品名に使うのは避けて「DWG形式のファイルを読み込み可能」のような記述的な使い方に留めるのが無難です。

## 制限と今後

正直に書いておくと：

- acadrustはまだ0.4.x。手元のサンプルは問題なく読めていますが、**実務の複雑な図面での互換性は未知数**です
- OCS（extrusion）は法線 z≈-1 のミラーのみ対応
- 線種（破線）・線幅は未反映
- 測量座標を持つ図面向けの平面直角座標系モードは未実装（やりたい）

## まとめ

- pure RustのDWGパーサー **acadrust** の登場で、「ブラウザだけでDWGを読む」が現実的になった
- `explode()` でプリミティブに分解 → INSERT再帰展開、が実装の骨格
- CRSのない図面は「単位選択 + ドラッグ配置」と割り切ると使い物になる
- `localIdeographFontFamily` を知っていると日本語グリフは1.4MBで済む
- 図面がサーバーに出ない構成は、CAD業界の機密要件と相性がいい

コードは全部公開しているので、DWGを地図に載せたい方の参考になれば嬉しいです。

https://github.com/groovyjovy/dwg-maplibre
