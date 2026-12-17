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

## 构建结果与验收

Linux SwiftShader 无窗口 Chrome 的四种组合全部通过实际选文件、文件双键/芳香键/空拓扑、Worker/控件有无及应有功能的端到端测试。默认与基础构建各通过 84 个库测试、2 个 WGSL 和 3 个 BVH 测试，3 个可选计时测试未执行。默认、基础、仅推断、仅密度的 WASM 分别为 893,595、737,097、781,107、848,370 字节（未压缩）。

- R6 源码 `6eb1f58b363ba9f944491407b9acf0c6d751bf2e`；默认及 QA-only 基础组合产物 `daf66ca9696eb448d728e09283d59bc98e665b57`。默认 WASM SHA-256 `7599db769ad38d36ff9e76c4abc55e0ec293a772e4eb3db00c4f990ea83a188a`，基础 WASM SHA-256 `f5bac25c827d53013aa9578183ae260082da742bcb0ea5d8e719fbbfe89661f1`；默认 HTML 与 R5 逐字节一致。
- M5 / 32 GB、Chrome 159.0.8154.59、Apple Metal-3、原生无窗口串行。默认和基础两种组合都通过文件键级与空拓扑、原子点击与原子拖动像素、准确回滚、撤销及 FPS。基础组合的 XYZ 和轨迹不发推断请求，也没有密度 Worker 或控件。默认组合复测了 CHGCAR 快速换文件/阈值、旧回包、被原子遮挡的表面拾取和可编辑结构，不改变前一版行为。
- 默认 R5 对 R6 的两个性能场景各 5 对、真实 Au 优先、交错顺序、同一 loopback 缓存与 1920×1080/DPR 1。每格为最小 / 中位 / 最大，除注明均为毫秒。rAF 不是 GPU 耗时或屏幕物理呈现。

| 场景 | 指标 | R5 | R6 |
|---|---|---:|---:|
| Au | 首帧 | 1215.9 / 1223.5 / 5875.8 | 1222.2 / 1223.1 / 1234.2 |
| Au | 完整导入 | 1880.6 / 1893.9 / 6539.0 | 1884.1 / 1890.6 / 1893.9 |
| Au | 首次有效拾取 | 1905.2 / 1938.5 / 6585.0 | 1934.3 / 1937.4 / 1942.0 |
| Au | rAF P95 | 16.7 / 16.8 / 16.8 | 16.7 / 16.8 / 16.8 |
| Au | 进程树采样 RSS 峰值（MiB） | 1501.9 / 1503.5 / 1545.4 | 1504.2 / 1505.2 / 1507.9 |
| 71³ | 首帧 | 40.5 / 45.8 / 47.8 | 29.7 / 39.6 / 44.1 |
| 71³ | 首次有效拾取 | 54.7 / 54.9 / 55.1 | 54.6 / 54.9 / 59.9 |
| 71³ | rAF P95 | 16.7 / 16.7 / 16.8 | 16.7 / 16.8 / 16.8 |

Au：11,222,395 条记录，实际拾取均与原始文件行及坐标一致（R5 有一次脚本先命中第 132,916 行，其余选到第 29,819 行）。每次都保留 6,823 条键、54,584 字节实例数据。R5 有一轮明显慢读，保留原结果，不据此宣称加速。周期：10,021,508 个逻辑实例，24,576 实际可见样本；均拾取源 O #24、副本 [52,46,52]。默认 R6 另验证精确合成 10,000,000 条 XYZ，首帧 1,225.2 ms，完整导入 2,815.1 ms，第 4,940,263 行与原文件匹配。见[逐次数据](m5-r6-optional-extensions-summary.json)。

仅默认组合部署到 [独立预览](https://81.71.84.163/atom-3d/versions/r6-extensions-6eb1f58b/)。HTTPS 缓存、发布字节及公开入口的原生无窗口冒烟通过；正式入口、主分支、正式 tag 不变。与上一个经过验证的候选未见稳定性能回退。后续同轮对照已经完成，见[最终验收](M5-R6-FINAL-REFACTOR-AB.md)。
