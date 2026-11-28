# Blitz beta.4 → beta.6 升级对照：workaround 清理与新功能

日期：2026-11-28
对照基线：cre-rust `7ac886d`（pin 到 beta.4 之后的主干 `ea07ee71` / anyrender `97d06af`）→ `483f929`（crates.io `blitz-*` beta.6 / anyrender 0.15.1）；注意 beta.6 的实际主干 HEAD 比我们旧 pin 又前进了约两周（直到 2026-11-28），期间新增的 commit 已按 subject 逐条筛查，没有对得上剩余 workaround 的修复。
上游历史：本地 cargo git checkout `blitz ea07ee7` 的 `92b11f1b`（2026-10-16 beta.4 版本 bump）..`ea07ee71`（2026-11-15，即我们 7ac886d pin 的主干 HEAD），共 181 个 commit；beta.6 发布包位于 crates.io，期间主干又前进到 2026-11-28。anyrender 用本地 checkout `97d06af`（我们旧 pin）的历史对照。两处 checkout 都没有 tag，但 beta.6 的实际源码是 crates.io 包，对应关系由 commit 内容确认（`27f5c777`、`795cddd5`、`aa5be85` 等均已进入 beta.6 源码）。

口径说明：`beta.4 → beta.6` 指 crates.io 发布的 beta.4 与 beta.6 两个包之间的全部变化。我们 7ac886d 时 pin 的是 beta.4 之后 181 个 commit 的主干（ea07ee71），所以下文区分“beta.6 已修”与“我们 pin 的主干已修”——多数修复（如 text-shadow）在我们升级到 beta.6 之前就已经生效。

## 结论速览

上游这 181 个 commit 中，与我们 workaround 直接相关的有两类：

1. **beta.6 已经修好、我们的补丁应重新评估/可以清理**：`<font size/face>` 属性（上游 `27f5c777`）、SVG pattern（上游 anyrender `aa5be85`，但我们的 tiny-skia 后端还没实现绘制）、`text-shadow`（上游 `795cddd5`，已进入我们 pin 的 ea07ee71，我们的性能补丁是配合它的）、box-shadow 几何与 CSS mask（已随 anyrender 0.15 API 落地）。
2. **上游仍没修，必须继续保留**：文档字体开关（无 font registry API）、U+FFFC 占位行、子树作用域 CSS、字体列表查询/`local()`、流式图片尺寸 API、ruby/MathML/multicol/分页、table 宽高与 inline border 的 CSS 改写、SVG 文档 CSS 传递（只部分覆盖）、SVG 字体数据库公开（仍私有）、每 line 一个 text-shadow layer 的批处理问题。

另外有一批**值得注意的上游新功能**：`mix-blend-mode`/`isolation`、`background-clip: text`、`-webkit-text-fill-color`、CSS mask、SVG filters、`<details>`、Taffy float 修复、Stylo 0.24、usvg 0.50、DevTools/CDP（与阅读器无关）、WPT tiny-skia/Skia 后端（可借鉴测试思路）。

---

## 一、可清理 / 应重新验证的 workaround

| # | 我们的 workaround | 上游修复 commit | 状态判断 |
|---|---|---|---|
| W1 | `<font size=N>` → inline `font-size`（`crates/cre-lib/src/lib.rs` `font_size_attributes_become_styles`，TODO 在 2743 行） | blitz-dom `27f5c777` “Map the font element's face and size attributes”（#1467），beta.6 的 `stylo/presentational_hints.rs:262,357` 已含 `parse_font_face_attr` | **部分可清理**：上游已把 `size`/`face` 映射为 CSS；但上游按 16px medium 换算，我们的 base 是阅读器字号（7 级：上游 54px vs 我们 48px）。清理前要决定是接受浏览器语义还是保留阅读器字号语义；`face` 属性那半边基本可删 |
| W2 | SVG `<pattern>` 用 resvg 预栅格化成 `<image>`（`prepare_inline_svgs` / `rasterize_unsupported_inline_svgs`，`7ac886d`、`619c4f6`） | anyrender `aa5be85` “Add pattern paint, and render SVG patterns”（#191）；Blitz `84dec072` 升级 anyrender 以支持 SVG filters | **基础已修，但我们的后端尚未消费**：beta.6 的 anyrender 有 `Paint::Pattern`，`cre-paint/src/lib.rs:2610` 已映射；`raster.rs:196-203` 的 `_ => {}` 说明 tiny-skia 光栅器还没画 pattern tile。实现 tile 绘制后可删预栅格化那一半（保留文档 CSS 传递和 SVG text 栅格化） |
| W3 | box-shadow 的 spread/半径/裁剪近似（历史补丁，7ac886d 已改为上游 `BoxShadowGeometry`） | `cf70559a`（#1024）、`fcdf67ae`（#1533） | **已由 483f929 的 API 适配完成**：`draw_box_shadow` 现在收 `box_shape/offset/spread/color/kind`；性能补丁 `87d3f85` 仍是我们光栅器的优化，不是 correctness workaround，继续保留 |
| W4 | text-shadow 由 `59f97ab`/`2b105ee` 的区域限缩（每 line 一个 filter layer 导致整页模糊） | `795cddd5`（#984，已进入我们 pin 的 ea07ee71，beta.6 也有） | **修复的是我们的性能问题，非上游 bug**：上游已实现 text-shadow 并且按 line 批处理，我们的补丁只是让 tiny-skia 别模糊整页。上游 `raster.rs:322` 的 TODO 指向“Blitz 按行 batch”仍成立（beta.6 的 `text_decorations.rs` 仍是按 line），保留 |
| W5 | `Paint::Pattern` 的 TODO（`raster.rs:202`）、PushMaskLayer clip 近似（`7ac886d`） | anyrender `aa5be85`、`abec906`（SVG masks）、Blitz `a946a0a7`（CSS masks 用 mask layer） | **API 已到位，实现欠账**：`PushMaskLayer` 在 483f929 已转发给 `painter.push_mask_layer`；真正的 mask 语义取决于我们后端，TODO 应改写为“our backend”，不再算上游 blocker |
| W6 | 早期 tiny-skia 缺失 clip/filter/image/conic gradient 等一整套能力（`b31a114`） | anyrender 0.15 自带 filter region、AntiAliasing、pattern 等 | **不是上游 blocker**：这些一直是我们的后端功能缺口，与版本无关；不能把 `cre-paint` 的实现当作“等上游修”删掉 |

## 二、仍需保留的 workaround（逐项列出，附上游证据）

| # | workaround（位置） | 为什么 beta.6 仍没有相应 API |
|---|---|---|
| K1 | `set_embedded_fonts` 重建 font context（`lib.rs:1110`） | 上游 beta.6 仍无 unregister/forget 文档已有 `@font-face` 的接口；beta.6 `net.rs` 只是注册 |
| K2 | `collect_lines` 跳过 U+FFFC 占位行（`lib.rs:1655`）和 `page_text` 去掉 U+FFFC（`text.rs:29`） | beta.6 的 `node/text.rs:53-76` 仍以 `INLINE_BOX_CHAR = '\u{FFFC}'` 表示 inline box；上游 `50bf2f23`（aspect-ratio）和 Parley 升级都没有改变 |
| K3 | `svg_font_database` + 内联 SVG `<text>` 的 resvg 栅格化（`lib.rs:2489, 4333`） | beta.6 的 `util.rs` 仍旧只 `load_system_fonts()`，font database 私有；上游只有 `f5ea1caf`（font-stretch descriptor）、`3a146c66`（family fallback），不涉及导出 |
| K4 | `font_size_attributes_become_styles` 与 `absolute_font_size_keywords_become_px`（`lib.rs:2743, 2873`；CSS 两路在 `net.rs:23-45`） | 上游 `27f5c777` 已映射属性但仍按 16px medium，阅读器字号语义不同；Stylo 0.24 仍不从文档取 medium |
| K5 | EPUB 的 `[data-spine-id]` 选择器加前缀（`cre-epub/src/lib.rs:1130`） | beta.6 `add_stylesheet_for_node` 仍只记录 owner、不作用域化；上游搜索 scoped stylesheets 没有对应实现 |
| K6 | `@font-face` 文本扫描与 `local()` 过滤（`cre-book/src/fonts.rs:13,39`；`cre-lua/src/lib.rs:3583`） | beta.6 的 font registry 仍私有，`font_faces_in` 查询、`getFonts` 的 used 状态、local() 支持（`af14e07f` 是“跳过不支持的 source”，不是实现 local()）都不存在 |
| K7 | 图片尺寸占位 SVG + `PlacedImage` 绘制（`lib.rs:4631`、`docs/IMAGES.md:221`） | beta.6 的 `net.rs::ImageHandler` 仍只接受字节、私有解码；上游 `50bf2f23` 改的是 aspect-ratio，不是 LVImageSource 式 size/pixels 分离 |
| K8 | `<ruby>` 改写（`cre-book/src/ruby.rs`）、MathML 翻译（`cre-mathml`）、multicol 剥离（`lib.rs:3225`）、CSS `page-break-*` 分页（`page_breaks.rs`）、table `width/height`→`min-width/min-height`（`lib.rs:3051`）、inline border→block（`lib.rs:2894`） | beta.6 搜索 ruby/mathml/column/page-break 均没有相应布局支持；`9f9c8e32` 只映射 `valign` 表现属性，`e3d360b7` 映射 cellspacing/cellpadding，不影响 width/height 的 CSS 语义 |
| K9 | SVG 文档 CSS 传递（`lib.rs:4192`） | 上游 `414b89b5` 只映射 inline SVG 的 overflow/transform 表现属性、`ea7cfe0e` 映射 SVG 表现属性到 CSS，均未把**外部文档**的级联样式传进独立 SVG 文档；`8228d15f` 只是写 namespace 声明 |
| K10 | SVG `<text>` 的热点例外（保留 vector 以维持链接）（`lib.rs:4365` 附近） | 无对应上游 API；与 K3 绑定 |

## 三、值得注意的上游新功能 / 行为变化

### 3.1 与阅读器直接相关（可评估启用或借鉴）

- **text-shadow 正式支持**（`795cddd5`，#984）：beta.4 没有，beta.6 有；已由我们的性能补丁配合。阅读器里 `text-shadow` 现在可放心用于装饰。
- **`<font size/face>` 表现属性**（`27f5c777`，#1467）：beta.6 已映射；可用于简化 W1（但字号语义差异要先决定）。
- **anyrender SVG pattern / filters / masks**（`aa5be85` #191、`84dec072` #1559、`abec906` #155、`a946a0a7` #1534）：pattern 的 `Paint::Pattern` 已在我们 `cre-paint` 映射；SVG filters 与 CSS mask 通过 `PushMaskLayer` 已经进入场景命令。要真正受益，需要在我们的 tiny-skia 后端补齐 pattern tile、mask layer 绘制。
- **SVG 呈现更完整**：`414b89b5`（overflow/transform）、`ea7cfe0e`（SVG 表现属性→CSS）、`d176ac4e`（裁剪到 root viewport）、`beaa796f`（isolated layer）、`8228d15f`（namespace 声明）。可能影响某些封面渲染；建议跑一次语料回归确认。
- **稳健性与 CSS**：`9b9471f2`（非 UTF-8 页面 lossy 解析而非 panic）、`9a93d470`（外链 CSS 去 BOM/@charset）、`b6bb45c5`（link type 大小写不敏感）、`3a146c66`（font-family 全不可用时回退默认 serif）、`af14e07f`（跳过不支持的 @font-face source）。其中 `af14e07f` 可能与 K6 的“声明了却加载不了字体”列表有关，值得复测。
- **Taffy float 修复一组**（`16ebc293` #980、`aa983ec7` #1378、`8aca42fc` #1390、`93044891` #1377、`c70a012b` #1443、`752ed2e4` #1451 等）、`3e3a96b8`（零尺寸文本不画）、`ae774d7f`（用未舍入的布局尺寸算 computed width/height）：可能影响分页结果，7ac886d 的升级验证记录显示 float 修复在 beta.4 pin 时已确认；beta.6 是同一 main 线，无额外动作。
- **Stylo 0.24 / parley 0.13 / usvg 0.50 / read-fonts 0.46 / skrifa 0.49**（`2288d67d`、`085114b3`、`7b72c22b`、`79f46393`、`a367c9ec`）：483f929 的依赖去重已经吃到这些收益；注意 `7ac886d` 中提到的 `<font size>` 差异即源于此（上游按 16px medium）。
- **字重模拟**：`6491729c`、`1299607b`、`656719ed`、`986a2dbd` 调 Vello/Apple embolden；我们用自己的 tiny-skia 后端，不受直接影响。

### 3.2 与阅读器关系不大但值得知道

- `mix-blend-mode` / `isolation: isolate`（`6fca6308`）、`background-clip: text`（`ac6f9f58`）、`-webkit-text-fill-color`（`e5929f9e`）、`<details>` `:open`（`53e9d81c`）：都是 beta.6 新支持的 CSS/HTML。
- CDP / DevTools（`a1670ef1`、`d6314502` 等）、`parley_code_editor`（`60c3baff`）：浏览器/编辑器方向，阅读器不需要。
- WPT 新增 tiny-skia 与 Skia CPU 后端（`e7cca1d3`、`ea07ee71`）：可作为我们光栅器兼容性测试的参照。
- `73ff15c0` DevtoolsProvider、`242eb067` js-framework-benchmark：与阅读器无关。

## 四、建议的后续动作（本次未改动代码）

1. `docs/REVIEW.md` R42 已关闭，本报告即那份清单；`cre-lib/Cargo.toml` 的失效引用已改指本报告。
2. 代码中的 `TODO(upstream)` 已更新：W2/W5 的阻塞点已从“上游没有 API”改成“我们后端没实现”；W1 的剩余点是字号语义选择；K1–K10 维持。
3. 若要删 W1/W2 的补丁，先加对照测试：`<font size=7>` 和 pattern SVG 的 fixture 已在仓库内（`font_size` 相关单测、`tests/...` 的 pattern fixture），用 beta.6 直接渲染做 A/B。
4. 对 beta.6 的 SVG 表现属性与 `link type` 修复跑一次本地 37 本书语料回归，确认没有新的 page-count/blank-page 变化。

## 附：commit 索引

我方：`7ac886d`（beta.4 pin + 主干升级适配）、`483f929`（beta.6 发布版 + anyrender 0.15 API 适配）、`619c4f6`（SVG CSS/pattern workaround）、`5581a14`（SVG 字体库）、`7014fa3`/`6c5ecda`（图片占位）、`aebffcb`/`753d458`（字体列表）、`59f97ab`/`2b105ee`（text-shadow 性能）、`f061d1d` 等（ruby）、`ee2f376`（table fixture）。

上游：`92b11f1b`（beta.4 bump）..`ea07ee71`（beta.4 pin 对应的主干 HEAD），重点 commit：`27f5c777`、`aa5be85`（anyrender）、`795cddd5`、`cf70559a`、`a946a0a7`、`6fca6308`、`ac6f9f58`、`e5929f9e`、`9b9471f2`、`9a93d470`、`3a146c66`、`af14e07f`、`414b89b5`、`ea7cfe0e`、`7b72c22b`、`2288d67d`、`e7cca1d3`。
