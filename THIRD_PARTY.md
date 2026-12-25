# 第三方组件

镜像和发布页包含以下模型、程序库、样式和字体，未作修改，版权归各自作者所有。许可全文在 `licenses/`，网页用到的几种也可以从设置页底部打开。

| 组件 | 用途 | 来源 | 许可 |
|---|---|---|---|
| CCIP `ccip-caformer-24-randaug-pruned` | 角色特征 | [deepghs/ccip_onnx](https://huggingface.co/deepghs/ccip_onnx) | OpenRAIL |
| `person_detect_v1.1_s` | 人物检测 | [deepghs/anime_person_detection](https://huggingface.co/deepghs/anime_person_detection) | MIT |
| `mobilenetv3_v1.4_dist` | 动漫/实拍分类 | [deepghs/anime_real_cls](https://huggingface.co/deepghs/anime_real_cls) | OpenRAIL |
| ONNX Runtime 1.32.0 | 模型推理 | [microsoft/onnxruntime](https://github.com/microsoft/onnxruntime) | MIT |
| endfield-ui（提交 `09b4d98`） | 界面样式 | [hhikr/endfield-ui-skill](https://github.com/hhikr/endfield-ui-skill) | PolyForm Noncommercial 1.0.0，**只能用于非商业用途** |
| 思源黑体 Noto Sans SC | 中文字体 | [@fontsource-variable/noto-sans-sc](https://www.npmjs.com/package/@fontsource-variable/noto-sans-sc) 5.3.2 | SIL OFL 1.1 |
| Saira | 西文字体 | [@fontsource-variable/saira](https://www.npmjs.com/package/@fontsource-variable/saira) 5.3.1 | SIL OFL 1.1 |

许可以上游页面的标注为准。OpenRAIL 模型附带使用限制，使用或再分发时同样需要遵守，说明见 [Responsible AI Licenses](https://www.licenses.ai/)。

其余 Rust 与 JavaScript 依赖均为 MIT、Apache-2.0、BSD、ISC、Zlib、Unicode 等宽松许可，完整清单见 `Cargo.lock` 和 `web/package-lock.json`。

飞牛 fnOS 是其所有者的产品，本项目为非官方工具，与其没有关联。

界面借鉴了《明日方舟：终末地》的设计风格，没有使用游戏的图片、标志或字体，与游戏的开发商和发行商没有关联。
