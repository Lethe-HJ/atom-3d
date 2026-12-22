# Rust/WebGPU structure workbench

Static Rust/WASM + wgpu, WebGPU only. Source XYZ files stay in the browser. The old
Vue/Three.js entry in the repository root is not part of this build.

## Run

With Rust 1.85.1 and matching wasm-bindgen CLI:

~~~sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.100 --locked
npm ci --prefix tools --include=dev --ignore-scripts
./build.sh
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist
~~~

Use current desktop Chrome at **http://127.0.0.1:8080/**, with hardware acceleration.
Public hosting requires HTTPS. Use the file picker to open a local single-frame
UTF-8 XYZ with four columns (`element x y z`). This prototype has ceilings of
20 million declared rows and 2 GiB of file bytes; those are validation limits,
not performance guarantees. Strict ExtXYZ and first-record V2000 MOL/SDF also
open locally; use the separate trajectory picker for multi-frame XYZ/ExtXYZ.
The built-in LiFePO₄ crystal shows its 28 atoms and unit cell.

## CIF preview and derived crystal workflows

Choose or drop a local single-block CIF 1.1 file (ASCII, max 32 MiB).
The structure Worker reads bounded blocks, preserves source-site labels and
occupancies, validates the input through EOF, then sends the first preview.
The inspector displays the reported cell and symmetry, and a picked image's
source site, applied operation, occupancy, and fractional coordinates. Exact
coincident partial occupancies are shown together in the picked-site details.
Zero-occupancy records are retained in the model but not drawn.

The supported subset requires fractional coordinates and explicit per-site
element symbols. File operations are validated for identity, closure and
cell metric; supported centering declarations are checked, but the
space group is **not inferred**. Only a declared P 1 may omit operations.
When a file states site multiplicity, known rounded special positions
(e.g. 0.3333) may be deduplicated within a documented 1e-4 fractional
tolerance, keeping the source coordinates and marking that approximation.
Unsupported or incomplete data fails without replacing the previous document.
The lattice inspector offers explicit cell edits, virtual supercell and P1
derived copies for supported CIF input. Its on-demand symmetry solver detects
space groups without editing the source; refined primitive and conventional
cell preparation are separate actions and downloads. Ordered CIF periodic
coordination contacts are a display heuristic, not authoritative bond order.
Source-declared bond geometry, partial occupancy and disorder are subject to
the documented export/analysis guards. See [CIF acceptance](benchmarks/CIF-ACCEPTANCE.md)
and [crystal analysis acceptance](benchmarks/STAGE4-ACCEPTANCE.md).

### 晶体切面与界面匹配

在 CIF 晶格面板填写有向 Miller 指数、三个完整平移周期重复数、起始切面位置、
法向附加厚度与独立的法向 PBC。准备后显示位点数、面积、法向盒高与核面间隙，
再独立下载 ExtXYZ，不修改源晶体。最多 100,000 位点；不静默丢弃声明键、部分占据、
无序或混合已知/未知氧化态。切面是有向平面的几何派生，不计算能量。

从「其他打开方式 → 晶体界面匹配」选择两个明确 PBC T T F 的有序 ExtXYZ 切面。
有界搜索比较整数超胞、相对取向和薄膜主应变（基底刚性不变），可键盘选择候选，
设定核面接触间距和外部附加厚度后生成独立 ExtXYZ。行列式上限 16，最多 16 个匹配，
不保证任意角度全局最优，不做能量弛豫或任意原子排布优化。界面控制与计算分别用
独立按需 Rust/WASM 模块，当前结构不被替换。新原子 ID 为整数，原始 ID 的来源记录
使用精确十进制文本 `source_id_decimal` 与 `source_has_id` 标记，避免外部读取器的
32 位整数限制。不对任意宽整数扩展字段提供全量外部软件兼容承诺。见 [界面验收](benchmarks/INTERFACE-ACCEPTANCE.md)。

### 导出高清 PNG

视图工具「导出 PNG」提供支持的 1×、2× 或精确同比例备选像素尺寸，允许透明背景。
真实 wgpu 离屏绘制复用当前相机、原子键、晶胞和电荷密度等值面；截取当前实际绘制
采样而不是补绘全部原子。导出不会扩大或改变当前画布，也不会静默降低抗锯齿质量。
显式准备后再下载，按需加载编码 Worker。默认开发构建启用；使用
`ATOM3D_IMAGE_UI=0 ./build.sh` 可构建不显示此控件的对照版。见
[PNG 验收](benchmarks/IMAGE-EXPORT-ACCEPTANCE.md)。

## Edit and export

Open a plain single-frame XYZ (up to 100,000 atoms), then expand **编辑与导出**.
Click an atom to change its element and absolute Å coordinates or to delete it.
Enter an element and coordinates to add an atom. The batch form replaces,
translates, or deletes all atoms matching one element. Each batch is one undo
operation, and deleting the final atom is rejected. Surviving IDs and atom order
remain stable within this session; plain XYZ does not store those IDs. Export
downloads an edited XYZ from the browser and keeps the
source comment, row order, and f64 round-trip precision. The original file is
not overwritten. MOL/SDF, periodic replicas, and trajectories remain read-only.

For supported local single-frame [**ExtXYZ**](https://github.com/libAtoms/extxyz#extended-xyz-specification) (up to 100,000 atoms / 16 MiB), edit
one atom’s position and, if no formal charge or oxidation state is declared, its
element. The Worker patches only the changed tokens of the original file by byte
range; it preserves the raw header, cell, explicit PBC, exact signed IDs, unknown
columns, row order and line endings. ExtXYZ add/delete and bulk edits are not yet
supported. Files with recognized calculation outputs (for example DFT energy,
forces or stress) are read-only, because reusing those results after edits would
mislabel the new structure. Unknown original fields are copied, not recomputed
or certified for the new geometry. Position edits and deletions rebuild the
bounded spatial index in the Worker; appends reuse it. The 10M viewer path
stays read-only.

## CHGCAR electron-density isosurfaces

Open a local **VASP 5 CHGCAR** or choose the public silicon fixture in the
**电荷密度 · CHGCAR** panel. The number input and slider set the isovalue in
electrons/Å³. The surface can be hidden or made more transparent without
regenerating its mesh. The uncompressed local limit is 128 MiB, with at most
16,777,216 scalar samples, 500,000 mesh vertices and 1,000,000 triangles.
Mesh requests are serialized and slider churn coalesces to the latest value.

The Rust/WASM Worker retains the x-fastest total-density grid, normalizes
the VASP samples by cell volume, and generates indexed Surface Nets triangles.
Mesh positions use the crystal basis and the viewer’s atom transform;
normals use the inverse-transpose basis. The preview is one unit cell, with
periodic neighbors used to build complete seam faces before clipping exactly to the cell. Only the first (total density) block is
shown; augmentation occupancies and magnetic density blocks are not rendered.
This displays existing density, not a new calculation. Transparency blends only
the nearest visible density shell over the atom scene, so rear layers do not
accumulate in triangle order. Visible density enables 4× MSAA up to 8,388,608
canvas pixels; the atom-only path remains single-sampled.

The [pyRho silicon example](https://github.com/materialsproject/pyrho/blob/415d6fe1657a8e0abb3faad9098373660662cd8c/test_files/CHGCAR.uc.vasp)
has two Si atoms and a 60 × 60 × 60 grid. Whole-file SHA-256:
`9591e79afab3bac0e9d10b18b19890baf733e4ebd428fd5bfec8c7e0d9e2c427`.
See the [upstream license](https://github.com/materialsproject/pyrho/blob/415d6fe1657a8e0abb3faad9098373660662cd8c/LICENSE)
and [VASP format documentation](https://vasp.at/wiki/index.php/CHGCAR#Format).

## Streaming and precision

- The Worker uses one persistent local file stream with a reusable BYOB buffer
  (adaptive reads up to 4 MiB) and feeds an incremental Rust parser. The parser supports split UTF-8 or CRLF, has a
  bounded record buffer, and verifies the final declared row count.
- Canonical coordinates (f64), element and original source-row ID remain with
  the Worker. A bounded adaptive octree chooses real atoms for the current
  frustum, with more detail when zoomed into a region. At most 24,576 points
  are sent in a snapshot; only one request is in flight at a time. The main
  thread reuses the WebGPU vertex buffer. There is no full-data transfer to
  the renderer or all-atom click scan.
- Initial framing is frozen from the first available atoms; a late outlier
  does not move the camera. Click **重置 / 适应完整范围** to fit the bounds read
  so far. Drag to rotate, Shift + drag or middle-button drag to pan, wheel
  to zoom. A newer file choice cancels the previous Worker.
- Click a **drawn** atom to see its original one-based source ID and
  coordinates (shown rounded to four decimal places, stored losslessly as
  parsed f64). Occlusion is resolved with the same sphere depth as rendering.
  Atoms omitted by LOD are not independently pickable in this prototype.

## Verification and next gate

~~~sh
cargo fmt --check
cargo test --locked
./build.sh
python3 benchmarks/generate_xyz.py /tmp/atom3d-10m.xyz
node benchmarks/smoke_worker.mjs /tmp/atom3d-10m.xyz 10000000
node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell /tmp/atom3d-10m.xyz
ATOM3D_EDITOR=1 node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell
python3 benchmarks/check_extxyz_edit_libatoms.py --write-fixture /tmp/alloy.extxyz
ATOM3D_EXT_EDIT_FIXTURE=/tmp/alloy.extxyz ATOM3D_EXT_EDIT_OUTPUT=/tmp/alloy-edited.extxyz \
  node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell
# With libAtoms extxyz==0.4.8 (development only):
python3 benchmarks/check_extxyz_edit_libatoms.py /tmp/alloy-edited.extxyz --original /tmp/alloy.extxyz
~~~

The fixture is an actual local file, not periodic instancing. Cloud smoke tests
use headless Chrome/SwiftShader and cover the picker, exact original coordinates,
malformed input, a superseded large import, and the 10M-row import. Do not use
these results as a physical-presentation or M5 benchmark.

Three independent clocks are available on the canvas: `data-import-first-preview-ms`
(first WebGPU preview frame submitted), `data-import-first-pick-ms` (first valid
user selection), and `data-import-complete-ms`. The [benchmark guide](benchmarks/README.md)
documents the exact file and the M5 acceptance procedure. See the [current roadmap status](../docs/ROADMAP-STATUS.md) for the separate M5 hardware and periodic runs and the remaining gates.

### 查看绘制帧率

在右侧 **检查器 → 显示** 下勾选 **显示 FPS**。画布右上角显示每秒成功提交的绘制帧数；拖动旋转或播放轨迹时观察。静止时按需绘制，读数会降到 0。这不是 GPU 耗时或显示器实际刷新率。


### 首屏与按需资源

首屏 HTML 内联工作台样式，同时开始加载主界面 JS 和 WASM。初始画面不下载
导入、轨迹、密度 Worker 或样本目录。打开样本库才拉取目录；选中条目不会下载样本，
点击加载或下载才开始。打开本地文件时加载对应的 Worker 与独立 WASM；
本地结构内容不会上传。原子和晶胞用的 1× 渲染管线先就绪，键、密度、4× MSAA
等管线只在实际绘制时创建，并在后续帧复用。

构建依旧使用 `./build.sh`。发布前在 `rust-viewer/` 执行
`npm ci --prefix tools --include=dev --ignore-scripts`，以固定版本 Binaryen 对浏览器入口做
体积优化、对结构和轨迹 Worker 做速度优化。仅解析 Worker 使用 SIMD 扫描换行；短十进制走与标准解析位级等价的快路径，长数字和指数格式仍走标准解析（不使用 fast-math；生产构建只带 Rust/WASM 生成代码，不带 npm 运行时依赖）。
部署产物保留原始文件，并为首屏/Worker 代码生成
确定性的 `.gz` 预压缩副本。Nginx 可在工作台 location 内配置
[`gzip_static on; gzip_vary on;`](../deploy/startup/nginx-workbench.conf)，保留
`.wasm` → `application/wasm`。配置前用 `nginx -V` 确认可用
`http_gzip_static_module`，用实际 HTTPS 请求验证 `Content-Encoding: gzip`；
单版本部署下不要把无哈希的应用 URL 配成长缓存。


### 样本文件的 IndexedDB 缓存

加载或下载站内样本时先读取当前浏览器的 IndexedDB，未命中才请求静态文件。
命中时不会向站点发出结构文件请求，不同浏览器或站点的缓存不共享。用户手动打开的
本机文件不写入这个缓存。首屏、打开样本目录、只选中样本都不会预下载结构文件。

完整缓存最多 512 MiB、64 份，单文件最多 384 MiB，按最近使用时间淘汰。网络响应
渐进读取，以 2 MiB 分块暂存；所有进行中的写入合计最多预留 384 MiB（8 份）。
只有验证完整响应后才在同一事务中发布条目并淘汰旧样本。关闭 Worker、下载中断或
暂存配额不足不会为了这次下载提前淘汰完整样本；网络读取仍可使用。
可在「样本库 → 清除样本缓存」主动清空，不会影响当前编辑。

随应用打包的样本缓存键含构建时的内容指纹。Nginx 的 `/atom-3d/sample-data/vN/`
文件应保持不可变，更新文件请更换文件名或目录版本并调整样本目录。初次打开网页
仍需要应用资源；缓存命中保证的是样本文件不重下，并不是离线安装整个工作台。

可用当前 Chrome 无窗口复查：
`node benchmarks/smoke_sample_cache.mjs "$CHROME" ./dist`。如需跑千万原子的样本，
为该命令设置 `ATOM3D_IDB_LARGE_PATH` 指向公开/合成测试文件。


### 晶格检查器

打开带晶胞的结构后，在右侧展开「晶格」。面板显示源晶胞矢量（Å）、边长、
α(b,c)/β(c,a)/γ(a,b)（度）、体积（Å³）和文件提供的逐轴周期边界；
没有标注 PBC 时不猜测。ExtXYZ 中可用双引号包裹的 `Origin="x y z"` 指定笛卡尔原点。
点选原子可查看相对源晶胞原点和基底、未经折回的分数坐标。
「显示晶胞边框」只影响绘制，不修改数据。普通 XYZ 没有晶胞，面板会隐藏。

内置 LiFePO₄ 可按 a/b/c 分别设置复制倍数，生成最多 2,000 万虚拟原子的超胞，
只存源原子并复用已有 LOD。超胞绘制外框；面板参数仍以源晶胞为准。
导入的 ExtXYZ 晶格支持检查；受支持的 CIF 另有基胞编辑、虚拟重复及派生导出（见上方）。
