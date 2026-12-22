# atom-3d

atom-3d 是在浏览器本地查看和编辑原子、分子与晶体结构的项目。

[打开正式工作台](https://81.71.84.163/atom-3d/) · [v0.1.0 发布说明](https://github.com/Lethe-HJ/atom-3d/releases/tag/v0.1.0)
使用支持 WebGPU 的新版桌面 Chrome。可以拖入文件或从样本库加载；本地结构不会上传。

## 新开发入口：Rust / WASM + wgpu

运行 `rust-viewer/build.sh`（先安装固定构建依赖），再以静态站点方式打开 `rust-viewer/dist/`。安装、运行和测试见
[Rust 查看器说明](rust-viewer/README.md)。集成开发版包含本地渐进导入、晶体分析、切面、界面匹配及高清 PNG 导出。开发分支不代表公网已更新。
架构见 [开发基线](docs/ARCHITECTURE.md)，阶段与验收见 [路线图](docs/ROADMAP.md)。

## 旧 Vue / Three.js 示例（独立参考）

以下命令仅用于旧示例；新入口不依赖 Vue/Three.js，也不运行 WebGL 回退。

## 推荐的 IDE 设置

[VSCode](https://code.visualstudio.com/) + [Volar](https://marketplace.visualstudio.com/items?itemName=Vue.volar)（并禁用 Vetur）。

## TypeScript 中 `.vue` 导入的类型支持

TypeScript 默认无法处理 `.vue` 导入的类型信息，因此我们使用 `vue-tsc` 替代 `tsc` CLI 进行类型检查。在编辑器中，我们需要 [Volar](https://marketplace.visualstudio.com/items?itemName=Vue.volar) 来使 TypeScript 语言服务能够识别 `.vue` 类型。

## 自定义配置

查看 [Vite 配置参考](https://vite.dev/config/)。

## 项目设置

安装 nvm
```zsh
curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/v0.39.7/install.sh | bash
```

```sh
nvm install 22.14.0
nvm use 22.14.0
npm install -g yarn
yarn
```

### 开发环境的编译和热重载

```sh
yarn dev
```

### 生产环境的类型检查、编译和压缩

```sh
yarn build
```

### 使用 [Vitest](https://vitest.dev/) 运行单元测试

```sh
yarn test:unit
```

### 使用 [ESLint](https://eslint.org/) 进行代码检查

```sh
yarn lint
```
