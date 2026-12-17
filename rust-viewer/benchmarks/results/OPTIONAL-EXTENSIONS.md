# R6：文件键不依赖可选插件

SDF/MOL 文件自带拓扑属于内置功能。显示开关、原始键级、显式空拓扑和 WebGPU 实例化渲染不依赖推断插件。推断插件与硅电荷密度默认都启用；可分别编译掉，不需要动态加载或外部代码。没有修改采样预算、画质、阈值、化学规则或结构文件的解析语义。

| 浏览器组合 | 构建参数 | 保留能力 |
|---|---|---|
| 默认 | 无 | 内置 + 推断 + 密度 |
| 基础 | `--no-default-features` | 内置原子、文件键、选择与编辑 |
| 仅推断 | `--no-default-features --features bond-inference` | 基础 + 成键推断 |
| 仅密度 | `--no-default-features --features charge-density` | 基础 + 硅等值面与表面拾取 |

在仓库根目录运行 `ATOM3D_DIST_DIR=/tmp/atom3d-core sh rust-viewer/build.sh --no-default-features` 即可构建基础组合。HTML 从同次生成的 WASM 导出派生，未启用的控件完全去除；省略密度时不分发密度 Worker。省略推断时没有 `BondSnapshot` 导出，普通 XYZ 和轨迹不产生推断请求，内置文件键仍可从结构 Worker 获得。保留通用的网格/材质渲染能力，不将裁剪后的构建误称为一个取消 GPU 网格支持的产品。

复测基础组合：
```sh
ATOM3D_TEST_DIST=/tmp/atom3d-core ATOM3D_COMPOSITION=1 \
  ATOM3D_OMIT_BOND_INFERENCE=1 ATOM3D_OMIT_CHARGE_DENSITY=1 \
  ATOM3D_ATOM_DRAG=1 ATOM3D_PICK_GUARD=1 \
  node rust-viewer/benchmarks/smoke_chrome.mjs /path/to/headless-chrome
```
在 Mac 上额外使用 `ATOM3D_NATIVE_CHROME=1`，不打开或激活桌面窗口。组合测试实际选择 SDF 的双键、芳香键和显式空拓扑，并检查 XYZ/轨迹发出的 Worker 请求，而不仅仅查看控件。硅样本/快速切换和整合测试可用 `ATOM3D_DENSITY_FILE`、`ATOM3D_DENSITY_RACE=1`、`ATOM3D_FEATURE_REGISTRY=1` 和 `ATOM3D_SURFACE_PICK=1`。
