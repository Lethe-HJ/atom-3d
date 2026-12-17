# 成键与密度的编译期注册

这一批将界面事件、文档生命周期和可选拾取入口移到编译期清单。清单绑定的是实际回调，不是标签。启动按声明顺序安装；释放按逆序；重复功能、多个独占拾取提供者在编译常量校验阶段拒绝。无可用工具时沿原子拾取路径；显式表面模式中的未命中不会变成原子选中。功能绑定一次，生命周期仅在文档事件分发，渲染帧不遍历清单。

密度与成键经事件衔接：CHGCAR 可用时暂停成键；换文件时关闭密度 Worker 和网格，复位面拾取控件并清理成键投影。显式键与显式空拓扑仍优先，不被推断替代。Worker 入口和网格/图元所有权仍由各功能适配器管理，已提交场景和回包版本检查不变，不是可动态安装插件的公共 API，也未引入任意多网格或通用材质系统。

## 验证

- 原生 Rust：83 个库测试，2 个 WGSL、3 个 BVH 测试通过；3 个可选计时测试未执行。
- Linux 无窗口 Chrome（SwiftShader）通过真实 60³ 硅 CHGCAR、旧文件/旧阈值回包、显式键 → 密度 → 显式空键 → 分子推断、表面拾取遮挡与原子模式、原子拖动/取消/撤销、编辑和 FPS。不能作为 M5 性能结论。
- 运行方式：`ATOM3D_FEATURE_REGISTRY=1 ATOM3D_DENSITY_FILE=/path/to/CHGCAR ATOM3D_DENSITY_RACE=1 ATOM3D_SURFACE_PICK=1 ATOM3D_BOND_FEATURE=1 ATOM3D_ATOM_DRAG=1 ATOM3D_EDITOR=1 ATOM3D_FPS=1 node rust-viewer/benchmarks/smoke_chrome.mjs /path/to/headless-chrome`。Mac 使用 `ATOM3D_NATIVE_CHROME=1`，不打开可见窗口。
