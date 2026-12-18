# Blitz workaround 对照（beta.4 → beta.6 → beta.8）


> **最新复核（2026-12-18，beta.6 → beta.8）** 见下方第一节；后面的 beta.6 对照保留为历史记录。

## 零、2026-12-18 beta.6 → beta.8 升级复核

升级基线：`483f929` 后 HEAD `44077e3` → 本次升级。依赖对齐为 blitz-dom / blitz-html / blitz-paint / blitz-traits `=0.3.0-beta.8`，anyrender `0.16`，anyrender_svg `0.17`，anyrender_vello_cpu `0.20` / vello_cpu `0.5`，parley `0.14`，stylo `0.26`，taffy `0.17`，usvg / resvg `0.51`，skrifa `0.50` / read-fonts `0.47`。

上游区间：blitz 主干 `1c447cb07`（v0.3.0-beta.6 tag）..`f3e1f42`（0.3.0-beta.8 release，#2024；中间 beta.7 为 `ac35274`），共约 120 个 commit（其中含 beta.6 tag 之后到 beta.8 前的全部主干变化）。

### 0.1 需要适配的 API / 行为变化（已落地）

- `PaintScene::draw_glyphs` / `GlyphRunCommand`：`hint: bool` → `pixel_snap: GlyphPixelSnap`（anyrender 0.16 / Blitz #1888）。`cre-paint` 的 vello-cpu replay 改为传 `cmd.pixel_snap`；tiny-skia 后端一直既不 hint 也不 snap baseline，语义不变。
- `BaseDocument::resolve(now)` → `resolve_frame(now)`；面向无时钟嵌入方的单帧解析改为 `resolve_at_time_origin()`（#1831）。`cre-engine-blitz` 的 settle 循环与 MathML 测量改用 `resolve_at_time_origin()`，等价于旧 `resolve(0.0)` 且不会触发时间回退断言。
- `blitz_paint::paint_scene` 的 `scale` 参数改为 `visual_zoom`，布局缩放改从 `doc.viewport().scale_f64()` 读取（#1970）。`PaintRequest.scale` 改名 `visual_zoom`：普通分页传 `1.0`，固定版面分页传 `fit`（否则普通页会被 viewport_scale 双倍缩放）。
- usvg 0.51 移除 `Options.fontdb`，改用 `Resolvers.font: &dyn FontResolver`（`FontdbResolver::new`）。`cre-engine-api::render_svg_scaled`（resvg 图片资源栅格化）已适配；`svg_font_database` 继续为 resvg 图片路径提供 reader fonts。
- 依赖树同步对齐：usvg/resvg 0.50→0.51、skrifa 0.49→0.50、read-fonts 0.46→0.47、parley 0.13→0.14、stylo 0.24→0.26、taffy 0.16→0.17；`Cargo.lock` 中字体解析器与 SVG 栈保持单版本。
- 上游新行为（无需我方改代码，但影响基线/可用性）：`@font-face unicode-range` 接入 fontique（`7c467fe`）、web font 加载后重算 font-relative units（`0de018d`）、SVG presentation attributes 扩展（`f76916a`，只映射 DOM 元素上的 hint，不把 HTML 文档 CSS 传进内联 SVG）、布局/边框/文字装饰按设备像素对齐（`0ffca45`、`b08953f`）、保留分数像素光栅图片绘制尺寸（`ecee2c7`）、multicol 基础实现（`6952488`）、legacy colors（`a1a6be3`）、image load/error events 与 request 跟踪（`898476d`、`c75b1cd`、`4e55c11`）。

### 0.2 已删除的兼容层

- **tiny-skia 后端能力补齐（2026-12-18，W2/W5/W6）**：`PushMaskLayer`、`Paint::Pattern`（并删除 pattern resvg 预栅格化）、`AntiAliasing`、glyph stroke/embolden/pixel_snap、stroke 变换缩放、filter DAG/edge mode/各向异性 blur 均已实现；相关回归见 cre-paint 单测与 cre-lib render 测试。
- **内联 SVG `<pattern>` 的 resvg 预栅格化（旧 W2）已删除（2026-12-18）**：tiny-skia 后端补齐 `Paint::Pattern` 后，`prepare_inline_svgs` 只负责把文档 CSS 画进内联 SVG，图案由 `anyrender_svg` 原生产出、由我方后端栅格化。`svg-pattern.epub` 回归测试与 `inline_svg_uses_document_css_and_pattern_fills` 覆盖。
- **内联 SVG `<text>` 的 resvg 预栅格化（旧 K3 文本半边 / K10）已删除**：上游 `49ca7ba`（#1889，Resolve SVG fonts through the document's Fontique FontContext）让内联 SVG 解析（`parse_svg` / `ImageHandler`）使用文档的 Fontique 上下文选字体，并在解析时把 `<text>` 转成矢量路径。我们的 `FontContext` 已注册 reader fonts 并设置 generic serif/sans-serif fallback，因此 `prepare_inline_svgs` 不再需要把含 `<text>` 的 SVG 换成 PNG；带 `<a>` 热点的图也不再有“保链接还是保文字”的例外（`contains_svg_anchor` 删除）。
  - 保留：`svg_font_database` 仍用于我们自己用 resvg 栅格化的图片资源（`<img src=*.svg>`、封面等）；`svg_text_falls_back_to_the_reader_font`、`svg_cover_text_is_drawn_with_the_reader_font` 继续覆盖。
  - 验证：`inline_svg_text_is_visible_on_a_page`、`inline_svg_text_is_left_as_vectors`、`inline_svg_uses_document_css_and_pattern_fills` 均通过。

### 0.3 复核后仍需保留的 workaround

| 项 | beta.8 复核结论 |
|---|---|
| W1 / K4 `<font size>` | 保留。Stylo 0.26 的 `from_html_size` 仍映射为 keyword，medium 仍是固定 16px；`face` 半边早已不需要（未实现）。 |
| W2 pattern 预栅格化 | **已删除（2026-12-18）**：cre-paint tiny-skia 后端实现 `Paint::Pattern`（透明 tile 栅格化 + repeat image），`prepare_inline_svgs` 不再用 resvg 预栅格化含 `<pattern>` 的内联 SVG。 |
| W4 text-shadow | 保留。beta.8 仍按 line 批处理（`draw_line_text_shadows`），`raster.rs` 的 tile/off-page 优化仍必要。 |
| W5 PushMaskLayer | **已实现（2026-12-18）**：tiny-skia 后端实现真正的 mask layer（透明层 + pop 时按 Alpha/Luminance 乘回外层），不再用 clip 近似；修复 sous-le-vent.epub 的 `shape-rendering=optimizeSpeed` 地图黑页。 |
| W6 tiny-skia 后端能力 | 保留；这些一直是我方后端实现，不是上游 blocker。 |
| K1 `set_embedded_fonts` 重建 font context | 保留。beta.8 仍无禁用/注销文档字体的公开接口（fontique 有 `unregister_font`，但 blitz-dom 未暴露）。 |
| K2 U+FFFC | 保留。beta.8 仍在 inline layout text 中注入 U+FFFC；`a526f67` 只让复制文本时跳过纯 inline-box 范围，不改变 `collect_lines` / `page_text` 看到的文本。 |
| K5 subtree CSS 作用域 | 保留。上游仍无子树作用域 stylesheet。 |
| K6 `@font-face` 扫描 / `local()` | 保留。beta.8 仍不暴露声明字体列表；`Source::Local` 仍直接 `return None`（net.rs 的 TODO 仍在）。unicode-range 现在由上游处理，我们的 CSS 扫描无需改动。 |
| K7 图片尺寸占位 / `PlacedImage` | 保留。`NetHandler` 仍是 bytes-only，ImageHandler 私有解码；新的 image events 不提供 size/pixels 分离 API。 |
| K8 ruby / MathML / page-break / table width/height / inline border | 保留。区间内无对应上游实现。**multicol**：上游 `6952488` 只是 block children 的基础实现（不切分、无 column-span / column-fill，纯 inline 容器仍单列），既无法被我们的纵向分页器消费，也与 crengine 忽略 `column-*` 的语义不同，`strip_multi_column_styles` 继续保留。 |
| K9 SVG 文档 CSS 传递 | 保留。`f76916a` 只把更多 SVG presentation attribute 映射成 DOM 上的 CSS hint，未把 HTML 文档级联 CSS 传入内联 SVG 的 usvg 解析。 |
| K10 SVG `<text>` 热点例外 | 已删除（随内联 SVG text 预栅格化一并删除）。 |

### 0.4 测试与基线

- `cargo test --workspace --all-features --no-fail-fast`：全部通过（cre-lib 61 lib + 117 integration + 3 scroll；其余 crate 全过；6 ignored 为 golden）。
- `cargo test --workspace --no-fail-fast`（默认 features）：全部通过。
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-features --all-targets -- -D warnings`：通过。
- Golden master 按 beta.8 重新生成并提交（`crates/cre-lib/tests/golden`）：页面数 / 目录 / xpointer / 文本基本保持；cjk-journey-west 两个设置在 Parley 0.14 / 布局对齐后有 1 页差异（1970→1969、1191→1190）及页界点移动，其余书页数不变；改动来自字形栅格、设备像素对齐与少量页界偏移。`scripts/engine_golden.sh determinism` 三次运行一致通过。

---

## 历史记录：beta.4 → beta.6（2026-11-28）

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

## 四、W1-W6 逐项复核（2026-11-28 二次验证）

二次验证不只看 commit subject，还核对了 beta.6 实际发布的源码、我们后端的实现状态和现有 fixture：

- **W1 - 不可直接删（语义差异成立）。** beta.6 的 stylo/presentational_hints.rs:357 确实把 font size 映射到 FontSize::from_html_size，但 stylo-0.24.0 的 values/specified/font.rs:887 把它变成关键字，再按固定 16px medium 换算；我们的 font_size_attributes_become_styles 按阅读器字号换算（size=7：上游 54px，我们按 18px base 得 48px；单测 font_tags_get_pixel_sizes_from_the_reader_size 已固化）。此外 face 属性确实已被上游覆盖，这一半可删。结论：保留 size 改写、可删 face 半边；删除前需要用户决定字号语义。
- **W2 - 现在不可删。** anyrender 0.15.1 的 pattern.rs 提供 Pattern::scene/tile、pattern_raster_size、fill_pattern_tiles_with；anyrender_svg 0.16 已用 PatternCache 生成 pattern 画笔。但我们 cre-paint/src/raster.rs:196-206 的 fill 仍把 Paint::Pattern 落到 _ 分支，stroke/glyph_run 也没有 pattern 分支；绿色 fixture（render_fixes.rs::inline_svg_uses_document_css_and_pattern_fills）依赖 resvg 预栅格化。要用上游方案必须先在 tiny-skia 后端实现 tile 栅格/缓存（有 helper 可复用，不是一行改动），再跑 fixture A/B。结论：保留预栅格化，W2 从上游没修改判为我们后端欠账。
- **W3 - 可清理，且已清理。** beta.6 的 anyrender draw_box_shadow(box_shape, offset, spread, color, kind) 与 NonUniformRoundedRect::spread 提供了正确的 spread/圆角/裁剪；我们 483f929 已改为直接调用。87d3f85 的区域模糊是当前后端的性能优化，与上游无关，保留。没有可删代码。
- **W4 - 不可删。** beta.6 的 blitz-paint/src/text_decorations.rs:647-671 明确仍按 line 批处理（draw_line_text_shadows），raster.rs:1189 的 tile 化/OffPage 跳过仍然必要；59f97ab 的提交记录把阴影页从 74s 降到 1.2s。上游没有批量到 element/paragraph 级，保留。
- **W5 - 需要拆开看。** PushMaskLayer 的转发在 483f929 已落地；beta.6 的 blitz-paint/src/render/mask.rs 会用 push_mask_layer(MaskMode::Alpha/Luminance)，而我们的 raster.rs:269-280 把它当 clip 处理：alpha mask 尚可近似，luminance mask 语义不对。本地 fixture/EPUB 中没有 CSS mask 用例，所以不会立刻出错，但这是我们的后端欠账，上游 API 已到位。注释已改为指向本报告 W2/W5；代码保留。
- **W6 - 不可删。** b31a114 补的是我们 tiny-skia 后端缺失的 clip/filter/image/box-shadow 等实现；anyrender 0.15 只提供 recording/command/helper，不替我们回放。beta.6 发布的 WPT runner 甚至新增了 tiny-skia 后端（e7cca1d3），说明这些后端能力仍需各自实现。保留。

复核实证：只读检查 beta.6 crates.io 源码、anyrender 0.15.1/anyrender_svg 0.16 API、本地 cargo test -p cre-lib --lib font_size_tests / inline_svg_tests、cargo test -p cre-lib --test svg_text、cargo check -p cre-paint -p cre-lib --all-features、绿色 fixture render_fixes.rs::inline_svg_uses_document_css_and_pattern_fills 的依赖路径，以及 cargo git 两个 checkout 的 old pin..HEAD 均为 0 commit（beta.6 发布版与我们旧 pin 的上游代码一致）。未临时删除任何 workaround、未改渲染代码。

净结论：W3 已清理；W1 只有 face 半边可清理（需先过语义决策）；W2/W5/W6/W4 都是我们自己的实现欠账或性能补丁，不能因为上游升级而删。

## 四、建议的后续动作（本次未改动代码）

1. `docs/REVIEW.md` R42 已关闭，本报告即那份清单；`cre-lib/Cargo.toml` 的失效引用已改指本报告。
2. 代码中的 `TODO(upstream)` 已更新：W2/W5 的阻塞点已从“上游没有 API”改成“我们后端没实现”；W1 的剩余点是字号语义选择；K1–K10 维持。
3. 若要删 W1/W2 的补丁，先加对照测试：`<font size=7>` 和 pattern SVG 的 fixture 已在仓库内（`font_size` 相关单测、`tests/...` 的 pattern fixture），用 beta.6 直接渲染做 A/B。
4. 对 beta.6 的 SVG 表现属性与 `link type` 修复跑一次本地 37 本书语料回归，确认没有新的 page-count/blank-page 变化。

## 附：commit 索引

我方：`7ac886d`（beta.4 pin + 主干升级适配）、`483f929`（beta.6 发布版 + anyrender 0.15 API 适配）、`619c4f6`（SVG CSS/pattern workaround）、`5581a14`（SVG 字体库）、`7014fa3`/`6c5ecda`（图片占位）、`aebffcb`/`753d458`（字体列表）、`59f97ab`/`2b105ee`（text-shadow 性能）、`f061d1d` 等（ruby）、`ee2f376`（table fixture）。

上游：`92b11f1b`（beta.4 bump）..`ea07ee71`（beta.4 pin 对应的主干 HEAD），重点 commit：`27f5c777`、`aa5be85`（anyrender）、`795cddd5`、`cf70559a`、`a946a0a7`、`6fca6308`、`ac6f9f58`、`e5929f9e`、`9b9471f2`、`9a93d470`、`3a146c66`、`af14e07f`、`414b89b5`、`ea7cfe0e`、`7b72c22b`、`2288d67d`、`e7cca1d3`。
