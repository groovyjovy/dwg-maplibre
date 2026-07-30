import maplibregl from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
import init, { parse_dwg } from "./dwg-parser/dwg_parser.js";

// 図面の中心を置く位置（初期値: 東京駅）。ドラッグや座標入力で動かせる
let anchor = { lng: 139.7671, lat: 35.6812 };
// 図面全体の回転角（度・反時計回り）。Shift+ドラッグや角度入力で変更できる
let rotationDeg = 0;
const METERS_PER_DEG_LAT = 110574;
const metersPerDegLon = () => 111320 * Math.cos((anchor.lat * Math.PI) / 180);
// z=0 での 1px あたりのメートル数（anchor 緯度）。
// MapLibre GL はズーム0で世界が 512px（256pxタイル前提の 156543.03 の半分）
const metersPerPixelZ0 = () =>
  78271.51696 * Math.cos((anchor.lat * Math.PI) / 180);

const statusEl = document.getElementById("status");
const fileInput = document.getElementById("file-input");
const unitSelect = document.getElementById("unit-select");
const fitBtn = document.getElementById("fit-btn");
const lngInput = document.getElementById("lng-input");
const latInput = document.getElementById("lat-input");
const rotInput = document.getElementById("rot-input");
const layerPanel = document.getElementById("layer-panel");
const layerList = document.getElementById("layer-list");

/** パース済みデータ（図面単位座標）。単位変更時に再投影する */
let drawing = null;
let visibleLayers = new Set();

const map = new maplibregl.Map({
  container: "map",
  style: {
    version: 8,
    // セルフホストのグリフ（Noto Sans CJK JP から生成、public/glyphs/ に同梱）。
    // 漢字・かなは localIdeographFontFamily でローカル生成されるため非CJK中心の縮小セット
    glyphs: `${location.origin}${import.meta.env.BASE_URL}glyphs/{fontstack}/{range}.pbf`,
    sources: {
      gsi: {
        type: "raster",
        tiles: ["https://cyberjapandata.gsi.go.jp/xyz/pale/{z}/{x}/{y}.png"],
        tileSize: 256,
        maxzoom: 18,
        attribution:
          '<a href="https://maps.gsi.go.jp/development/ichiran.html" target="_blank">国土地理院</a>',
      },
    },
    layers: [{ id: "gsi", type: "raster", source: "gsi" }],
  },
  center: [anchor.lng, anchor.lat],
  zoom: 15,
  maxZoom: 24,
});
map.addControl(new maplibregl.NavigationControl(), "top-right");
window.__map = map; // デバッグ・動作確認用
map.addControl(new maplibregl.ScaleControl({ unit: "metric" }), "bottom-left");

function setStatus(text, isError = false) {
  statusEl.textContent = text;
  statusEl.classList.toggle("error", isError);
}

/** 図面単位 → 経緯度。図面中心を anchor に合わせ、rotationDeg だけ回転する */
function makeProjector(bounds, unitMeters) {
  const cx = (bounds[0] + bounds[2]) / 2;
  const cy = (bounds[1] + bounds[3]) / 2;
  const mPerLon = metersPerDegLon();
  const rad = (rotationDeg * Math.PI) / 180;
  const cos = Math.cos(rad);
  const sin = Math.sin(rad);
  return ([x, y]) => {
    const dx = (x - cx) * unitMeters;
    const dy = (y - cy) * unitMeters;
    const rx = dx * cos - dy * sin;
    const ry = dx * sin + dy * cos;
    return [anchor.lng + rx / mPerLon, anchor.lat + ry / METERS_PER_DEG_LAT];
  };
}

function buildGeoJson(data, unitMeters) {
  const project = makeProjector(data.bounds, unitMeters);

  const lines = {
    type: "FeatureCollection",
    features: data.lines.map((l) => ({
      type: "Feature",
      properties: { layer: l.layer, color: l.color },
      geometry: { type: "LineString", coordinates: l.coords.map(project) },
    })),
  };
  const texts = {
    type: "FeatureCollection",
    features: data.texts.map((t) => ({
      type: "Feature",
      properties: {
        layer: t.layer,
        color: t.color,
        text: t.text,
        // メートル換算のテキスト高さ（ズーム連動サイズ計算用）
        hm: t.height * unitMeters,
        rotation: -(t.rotation + rotationDeg), // CAD は CCW、MapLibre の text-rotate は CW
      },
      geometry: { type: "Point", coordinates: project(t.at) },
    })),
  };
  const points = {
    type: "FeatureCollection",
    features: data.points.map((p) => ({
      type: "Feature",
      properties: { layer: p.layer, color: p.color },
      geometry: { type: "Point", coordinates: project(p.at) },
    })),
  };

  // 回転を考慮して四隅を投影し外接矩形をとる
  const corners = [
    project([data.bounds[0], data.bounds[1]]),
    project([data.bounds[2], data.bounds[1]]),
    project([data.bounds[2], data.bounds[3]]),
    project([data.bounds[0], data.bounds[3]]),
  ];
  const llBounds = [
    Math.min(...corners.map((c) => c[0])),
    Math.min(...corners.map((c) => c[1])),
    Math.max(...corners.map((c) => c[0])),
    Math.max(...corners.map((c) => c[1])),
  ];
  return { lines, texts, points, llBounds };
}

function ensureMapLayers() {
  if (map.getSource("dwg-lines")) return;

  map.addSource("dwg-lines", { type: "geojson", data: emptyFC() });
  map.addSource("dwg-texts", { type: "geojson", data: emptyFC() });
  map.addSource("dwg-points", { type: "geojson", data: emptyFC() });

  map.addLayer({
    id: "dwg-lines",
    type: "line",
    source: "dwg-lines",
    paint: {
      "line-color": ["get", "color"],
      "line-width": 1.4,
    },
  });
  // ドラッグ用の当たり判定（太く透明な線）
  map.addLayer({
    id: "dwg-lines-hit",
    type: "line",
    source: "dwg-lines",
    paint: {
      "line-color": "#000",
      "line-opacity": 0,
      "line-width": 12,
    },
  });
  map.addLayer({
    id: "dwg-points",
    type: "circle",
    source: "dwg-points",
    paint: {
      "circle-radius": 3,
      "circle-color": ["get", "color"],
    },
  });
  map.addLayer({
    id: "dwg-texts",
    type: "symbol",
    source: "dwg-texts",
    layout: {
      "text-field": ["get", "text"],
      "text-font": ["NotoSansJP-Regular"],
      "text-size": textSizeExpression(),
      "text-rotate": ["get", "rotation"],
      "text-anchor": "bottom-left",
      "text-allow-overlap": true,
      "text-ignore-placement": true,
    },
    paint: {
      "text-color": ["get", "color"],
    },
  });
}

function emptyFC() {
  return { type: "FeatureCollection", features: [] };
}

// テキスト高さ（m）が画面上で実寸になるようズームに応じてサイズを変える
function textSizeExpression() {
  const k = 1 / metersPerPixelZ0();
  return [
    "interpolate",
    ["exponential", 2],
    ["zoom"],
    0,
    ["*", ["get", "hm"], k],
    24,
    ["*", ["get", "hm"], k * 2 ** 24],
  ];
}

function applyLayerFilter() {
  const visible = ["in", ["get", "layer"], ["literal", [...visibleLayers]]];
  for (const id of ["dwg-lines", "dwg-lines-hit", "dwg-texts", "dwg-points"]) {
    map.setFilter(id, visible);
  }
}

function renderLayerPanel(layers) {
  layerList.innerHTML = "";
  for (const name of layers) {
    const label = document.createElement("label");
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = true;
    cb.addEventListener("change", () => {
      if (cb.checked) visibleLayers.add(name);
      else visibleLayers.delete(name);
      applyLayerFilter();
    });
    label.appendChild(cb);
    label.appendChild(document.createTextNode(name));
    layerList.appendChild(label);
  }
  layerPanel.hidden = layers.length === 0;
}

let currentBounds = null;

function refresh({ fit = false } = {}) {
  if (!drawing) return;
  const unitMeters = Number(unitSelect.value);
  const { lines, texts, points, llBounds } = buildGeoJson(drawing, unitMeters);
  ensureMapLayers();
  map.getSource("dwg-lines").setData(lines);
  map.getSource("dwg-texts").setData(texts);
  map.getSource("dwg-points").setData(points);
  map.setLayoutProperty("dwg-texts", "text-size", textSizeExpression());
  applyLayerFilter();
  currentBounds = llBounds;
  syncAnchorInputs();
  if (fit) fitToDrawing();
}

function syncAnchorInputs() {
  lngInput.value = anchor.lng.toFixed(6);
  latInput.value = anchor.lat.toFixed(6);
  rotInput.value = Math.round(((rotationDeg % 360) + 360) % 360);
}

function fitToDrawing() {
  if (!currentBounds) return;
  map.fitBounds(
    [
      [currentBounds[0], currentBounds[1]],
      [currentBounds[2], currentBounds[3]],
    ],
    { padding: 60, maxZoom: 22, duration: 400 }
  );
}

async function loadFile(file) {
  if (!file) return;
  setStatus(`${file.name} を読み込み中…`);
  try {
    const bytes = new Uint8Array(await file.arrayBuffer());
    const json = parse_dwg(bytes);
    drawing = JSON.parse(json);
    visibleLayers = new Set(drawing.layers);
    renderLayerPanel(drawing.layers);
    refresh({ fit: true });
    fitBtn.disabled = false;
    const w = drawing.warnings.length
      ? ` / 警告 ${drawing.warnings.length} 件（ホバーで表示）`
      : "";
    statusEl.title = drawing.warnings.join("\n");
    if (drawing.warnings.length) console.warn("DWG warnings:", drawing.warnings);
    setStatus(
      `${file.name}: エンティティ ${drawing.entity_count} 件 → 線 ${drawing.lines.length} / 文字 ${drawing.texts.length} / 点 ${drawing.points.length}${w}`
    );
  } catch (e) {
    console.error(e);
    setStatus(`読み込み失敗: ${e.message ?? e}`, true);
  }
}

fileInput.addEventListener("change", () => loadFile(fileInput.files[0]));
unitSelect.addEventListener("change", () => refresh({ fit: true }));
fitBtn.addEventListener("click", fitToDrawing);

// 座標入力で図面を任意の経緯度へ移動
function applyAnchorInputs() {
  const lng = Number(lngInput.value);
  const lat = Number(latInput.value);
  if (!Number.isFinite(lng) || !Number.isFinite(lat)) return;
  if (Math.abs(lat) > 85 || Math.abs(lng) > 180) return;
  anchor = { lng, lat };
  refresh({ fit: true });
}
lngInput.addEventListener("change", applyAnchorInputs);
latInput.addEventListener("change", applyAnchorInputs);

// 角度入力で図面を回転
rotInput.addEventListener("change", () => {
  const deg = Number(rotInput.value);
  if (!Number.isFinite(deg)) return;
  rotationDeg = deg;
  refresh();
});

// 図面を地図上でドラッグして移動
const DWG_LAYER_IDS = ["dwg-lines-hit", "dwg-texts", "dwg-points"];
let drag = null;
let dragRaf = false;

function onDragMove(e) {
  if (!drag) return;
  if (drag.rotate) {
    // anchor（図面中心）から見た開始点→現在点の角度差だけ回転する
    const a0 = Math.atan2(
      drag.start.lat - drag.anchor0.lat,
      drag.start.lng - drag.anchor0.lng
    );
    const a1 = Math.atan2(
      e.lngLat.lat - drag.anchor0.lat,
      e.lngLat.lng - drag.anchor0.lng
    );
    rotationDeg = drag.rotation0 + ((a1 - a0) * 180) / Math.PI;
  } else {
    anchor = {
      lng: drag.anchor0.lng + (e.lngLat.lng - drag.start.lng),
      lat: drag.anchor0.lat + (e.lngLat.lat - drag.start.lat),
    };
  }
  // mousemove 毎の setData は重いのでフレームに間引く
  if (!dragRaf) {
    dragRaf = true;
    requestAnimationFrame(() => {
      dragRaf = false;
      refresh();
    });
  }
}

function endDrag() {
  drag = null;
  map.off("mousemove", onDragMove);
  map.getCanvas().style.cursor = "";
  refresh();
}

for (const id of DWG_LAYER_IDS) {
  map.on("mousedown", id, (e) => {
    if (!drawing) return;
    e.preventDefault(); // 地図のパンを抑止して図面だけ動かす
    drag = {
      start: e.lngLat,
      anchor0: { ...anchor },
      rotate: e.originalEvent.shiftKey,
      rotation0: rotationDeg,
    };
    map.getCanvas().style.cursor = "grabbing";
    map.on("mousemove", onDragMove);
    map.once("mouseup", endDrag);
  });
  map.on("mouseenter", id, () => {
    if (drawing && !drag) map.getCanvas().style.cursor = "move";
  });
  map.on("mouseleave", id, () => {
    if (!drag) map.getCanvas().style.cursor = "";
  });
}

// ドラッグ＆ドロップ対応
const mapEl = document.getElementById("map");
mapEl.addEventListener("dragover", (e) => e.preventDefault());
mapEl.addEventListener("drop", (e) => {
  e.preventDefault();
  loadFile(e.dataTransfer.files[0]);
});

syncAnchorInputs();
await init();
setStatus("準備完了 — DWGファイルをドロップするか選択してください");
