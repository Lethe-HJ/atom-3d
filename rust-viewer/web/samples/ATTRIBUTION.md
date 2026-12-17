# atom-3d 结构样本的来源与许可

- LiFePO₄：仓库内已有的 28 位点结构，保留原始数据及氧化态，原始
  来源 [Materials Project mp-19017](https://next-gen.materialsproject.org/materials/mp-19017)。
- 合成 XYZ、SDF 和轨迹对照文件：atom-3d 回归测试与确定性数据生成器，
  见 [MIT 许可](./LICENSE-MIT.txt)。分子小样本是几何测试数据，
  不是实验结构。千万原子基准是合成数据。
- 纳米金是 TU Hamburg 的公开模拟快照
  [DOI 10.15480/336.2393](https://doi.org/10.15480/336.2393)，
  [来源 ZIP](https://tore.tuhh.de/dspace-cris-server/api/core/bitstreams/1143bccd-1f29-447d-ae5f-6b52e1fbac08/content)，
  [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)。
  XYZ 转换仅保留占据的 11,222,395 个 Au 位点及其坐标；
  原晶胞和原始位点 ID 不在这个 XYZ 版本。
- 剑桥 GST 轨迹：Felix C. Mocanu 和 Konstantinos Konstantinou 的
  [Ge₂Sb₂Te₅ 玻璃、液体与结晶研究数据，DOI 10.17863/CAM.26412](https://doi.org/10.17863/CAM.26412)，
  [来源 ZIP](https://api.repository.cam.ac.uk/server/api/core/bitstreams/41e233e0-5329-48bd-bc64-b832cdc5541c/content)。
  201 帧玻璃轨迹来自原始 `glassGAP7K.xyz`，只移除了每帧旧版
  Quippy 的 `Atoms. ` 前缀，坐标及剩余列不变。此衍生文件同样采用
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)。

- 电荷密度面板的硅样本：Materials Project [pyRho 的 CHGCAR.uc.vasp](https://github.com/materialsproject/pyrho/blob/415d6fe1657a8e0abb3faad9098373660662cd8c/test_files/CHGCAR.uc.vasp) 原文件，
  [上游许可](https://github.com/materialsproject/pyrho/blob/415d6fe1657a8e0abb3faad9098373660662cd8c/LICENSE)；
  服务器同目录有原许可副本 `CHGCAR-pyrho-Si.LICENSE.txt`。60 × 60 × 60 网格，
  SHA-256 `9591e79afab3bac0e9d10b18b19890baf733e4ebd428fd5bfec8c7e0d9e2c427`。
