# cre-rust 外部依赖审计与瘦身建议（2026-12-14）

审计对象：HEAD `0deec0b`（docs: rewrite README around the engine seam），15 个 workspace crate。
方法：`cargo metadata` 全 resolve 图可达性模拟（逐个“ban 掉某直接依赖后还有多少包可达”）、
各 crate 的 `Cargo.toml` 与 registry 中上游 crate 的 features/依赖声明、源码使用面 grep、
`docs/blitz-beta6-workaround-review.md`（W2/K3 等既有结论）、git 历史。未改动任何代码。

## 执行状态

第一梯队三项已落地（2026-12-14，各一个 commit）：

| commit | 内容 | 直接声明变化 | 锁文件变化 |
|---|---|---|---|
| `2c1cbad` | 删 cre-book 的 `libc` 死声明 | −1 | 无（libc 仍由 cre-lib/cre-lua 使用） |
| `88d5eb5` | 两处 PNG 编码改走 `image::codecs::png::PngEncoder`，删 cre-engine-api/cre-lib 的 `png` 声明 | −2 | 无（png 仍由 image/blitz-dom 带入） |
| `a842b47` | anyhow/base64/percent-encoding/url/roxmltree/memmap2/image/zip 收敛到 `[workspace.dependencies]` | 声明处 26 处归一为 8 条 workspace 条目 | 字节级不变（包集合 314 → 314） |
| `ae83be5` | 第二梯队：ttf-parser 迁到 skrifa（字形轮廓/墨迹边界/MATH 度量/字体名） | −1 | 314 → 313（skrifa 已在图中） |

验证：`cargo check --workspace --all-targets`、`cargo fmt --check`、clippy 全仓无告警、
`cargo test --workspace` 全绿；新增 `encode_png_roundtrips_rgba_pixels` 回归测试。
第二梯队的 ttf-parser 迁移也已落地：十页 A/B 渲染逐字节一致（含 CFF 字体与 CJK 回退），
golden 失败集合与基线完全一致，deslop-please 与 D1 检查通过。第三梯队未动。

## 结论摘要

“减少外部依赖数量”有三个不同口径，必须分开看，否则容易白忙：

1. **直接声明数**：workspace 里写了多少个外部 crate 名——共 **30 个不同的名字**。
2. **锁文件包数**：`Cargo.lock` 里实际解析出的不同包（名+版本）——含 dev/build、全平台共 299 个包 / 292 个名字。
3. **实际编译进某目标二进制的包数**：Kindle（armv7）默认构建只编其中一部分。

核心发现：**大多数直接依赖删掉声明并不能减少锁文件**，因为 blitz-dom、image、usvg 等
传递依赖已经把同一个包带进来了（逐个模拟验证，见下表）。真正能减少总数的主要有三条路：

- 删掉确实没人用或有独占子树的少数直接依赖（`libc` 是确凿死依赖，另有 regex/zip/lz4/comrak 等独占小子树）；
- 关掉上游 feature（blitz-dom 的 `woff`、`text-transform-icu`，comrak 做成可选等）；
- 处理 dev-only 的 proptest 子树（18 个包）。

最大的部分不在我们自己声明的依赖上：**cre-engine-blitz 一棵子树独占 124 / 277 个名字（45%）**
（stylo、parley、icu_*、html5ever、cssparser、taffy 等），这部分只能靠上游 blitz 本身瘦身，
或将来用基于 cre-engine-api 的替代引擎，短期内动不了。

## 基线数字（HEAD 0deec0b）

用 `cargo metadata` resolve 图按边种类算可达外部包（全平台合并口径，这是“总数”最常用的口径）：

| 口径 | 外部包（名+版本） | 不同名字 |
|---|---:|---:|
| normal | 262 | 258 |
| normal + build | 281 | 277 |
| normal + build + dev（= 全锁文件） | 299 | 292 |

按目标过滤后（`cargo tree --target … -f "{p}"`，含 15 个 workspace crate，减去即外部）：

| 目标 | normal | normal+build | +dev |
|---|---:|---:|---:|
| x86_64-linux | 330 包 / 234 名 | 355 / 253 | 374 / 266 |
| armv7-linux（Kindle） | 328 包 / 232 名 | 353 / 251 | 372 / 264 |

dev-only 独占共 18 个包 / 15 个名字，全部来自 cre-lib 的 `proptest` 一条链：
proptest、rand 0.10、rand_core 0.10、rand_xorshift、bit-set、bit-vec、chacha20、cpufeatures、
errno、getrandom 0.4、linux-raw-sys、r-efi、rustix、rusty-fork、tempfile、unarray、
wait-timeout、quick-error 1.2。

重复版本只有 7 个名字（全部是上游生态造成，本地无法靠 pin 消除，见后文）：miniz_oxide
（0.8 由 png/fdeflate 带入、0.9 由 flate2 带入）、roxmltree（0.20 由 simplecss/fontconfig-parser
带入、0.21 是我们的与 fontique/usvg 的）、quick-error（1 由 rusty-fork 的 dev 链带入、2 是
image-webp 的）、rand（0.8 由 bumpalo/crossbeam 等、0.10 由 proptest dev 链）、rand_core、
syn（2 与 3）、synstructure（0.13 与 0.14）。

## “删掉某直接依赖能减多少”模拟结果

方法：在 resolve 图中把所有 workspace crate 到该名字的边全部切断，看还有多少包可达
（normal+build 口径，基线 281 包 / 277 名）。这回答的是“删声明到底减不减总数”：

| 直接依赖 | 删除后包数变化 | 独占被带走的名字 | 说明 |
|---|---:|---|---|
| comrak | −9 | comrak, caseless, entities, fearless_simd(_macros), finl_unicode, memchr-n, typed-arena, unicode-normalization | cre-markdown 独占一棵小子树 |
| mlua | −8 | mlua, mlua-sys, mlua_derive, bstr, cc, find-msvc-tools, pkg-config, shlex | LuaJIT 是产品核心，不能删（见下） |
| regex | −4 | regex, regex-automata, regex-syntax, aho-corasick | memchr 仍被别人带入 |
| zip | −3 | zip, arbitrary, derive_arbitrary | arbitrary 是 zip 的 fuzzing target 依赖也进锁文件 |
| lz4_flex | −2 | lz4_flex 等 2 个 | 只用在 chunk.rs 两个调用点 |
| resvg（直接声明） | −2 | resvg, rgb | usvg 仍由 blitz 的 svg feature 带入，不减 |
| anyhow | −1 | anyhow | 29 个文件在用，删它要全仓改错误类型，收益与成本严重不对称 |
| ttf-parser | −1 | ttf-parser | 只有我们两个 crate 在用（见迁移建议） |
| jpeg-decoder | −1 | jpeg-decoder | 靠它做 DCT 缩放解码省内存，删了伤 Kindle 内存（见下） |
| base64 / percent-encoding / url / roxmltree / image / png / libc / memmap2 / read-fonts / kurbo / peniko / tiny-skia / anyrender / parley | 0 | 无 | 均已被 blitz-dom、image、usvg、parley 等传递带入，删直接声明总数不变 |

顺带模拟的整体子树（非单个直接依赖）：

| 假设 | 能减少的名字数 | 代价 |
|---|---:|---|
| 整个 cre-engine-blitz 不编（engine-blitz feature 关掉） | 124 | 没有替代引擎，HTML 书无法渲染，目前只是理论值 |
| usvg+resvg 一起去掉 | 13 | blitz 的 svg feature 与我们的 SVG 栅格化当场都断（见 resvg 一节） |
| blitz-dom 关 `woff` | 3（wuff, brotli-decompressor, alloc-no-stdlib） | EPUB 里的 WOFF 字体失效 |
| blitz-dom 关 `text-transform-icu` | 2（icu_casemap, icu_casemap_data） | 非 ASCII 的 CSS text-transform 失效 |
| comrak/cre-markdown 不编 | 9（同上表） | Markdown 格式不可用 |

注：各行不能简单相加——子树之间有重叠，实际收益以上表逐项模拟为准。

## 逐项评估

### 确凿可删（死代码）

**`libc` 在 cre-book 中完全没有使用。** cre-book 的 `src/` 里 grep `libc` 为零次，它是在
S3 重构（commit `2750d6d`，把 chunk budgets 搬进 cre-book）时被一起搬过去的残留声明。
`cargo check -p cre-book` 通过。删掉它直接声明数 −1（锁文件里 libc 仍由 cre-lua/cre-lib
的真实使用保留：lib/process_memory.rs 用 malloc_trim/sysconf，cre-lua 用 malloc），零风险。

### 删声明不减总数、但值得做的“卫生”项

这些动了能减少直接声明数和维护面，但锁文件包数不变，目标若是“总数”则不要高估收益：

- **`png`（cre-engine-api、cre-lib 两处直接声明）**：实际用法只有编码端，两处各 4 行
  `png::Encoder` 把像素写成 PNG 字节。两个 crate 本来就直接依赖 `image`，改用
  `image::codecs::png::PngEncoder` 即可删掉这两处声明。
- **`percent-encoding`**：9 个文件只用了 `percent_decode_str` 一个函数。自写百分号解码约
  20 行，但要注意它的语义（不把 `+` 当空格、非法序列原样保留、产出字节再 lossy 转码）。
  总数收益为 0（url 一直带着它），属于可选的纯洁癖项，不建议为它单独冒回归风险。
- **`base64`**：FB2 内嵌图片、data URI 解码在用。手写 base64 是经典易错区且总数收益为 0，
  **不建议手写**，保留声明即可。
- **`url`**：用法很轻（`Url::parse`、`from_directory_path`，以及 cre-engine-api 里
  `fetch(&url::Url)` 的 trait 签名）。cre-book 已有自己的 normalize_path，做路径归一化
  的替代是可行的，但 trait 签名绑着 url::Url 类型，改 port API 会波及 blitz 适配层，
  而且总数收益为 0（blitz-dom 带入），不值得。
- **`roxmltree`**：EPUB 目录（22 处）、FB2（9 处）、blitz 的 MathML（2 处）在用。手写 XML
  解析器对付真实世界的书是高风险（实体、命名空间、恶意输入见 REVIEW R43），且总数收益
  为 0（fontique/taffy/usvg 带 0.21、simplecss 带 0.20）。保留。

### 有真实总数收益的小项（建议按序评估）

1. **proptest dev 子树（−18 包 / −15 名，仅限 dev 口径）**：它只支撑
   `cre-lib/src/pagination/windows.rs` 里一个 200 例的 property 测试。用一个 30 行的
   确定性伪随机 harness（xorshift + 固定种子循环）完全可以覆盖同一不变量测试，
   代价是丢掉 proptest 的自动缩减失败用例能力。分页窗口不变量是历史 bug 高发区
   （P0–P5 重构），是否替换请权衡测试价值。
2. **comrak（−9，仅当 cre-markdown 整体不编时）**：cre-markdown 已用
   `default-features = false`，但 comrak 本体仍独占 phf 全家桶（构建期）、entities、
   caseless、finl_unicode、typed-arena 等 9 个名字。218 行的胶水代码背后是整套
   CommonMark/GFM 解析（脚注、表格、任务列表等扩展都在 md_options 里开着），
   自写子集解析器不可靠。**建议的减法是产品层面**：把 cre-lib 对 cre-markdown 的依赖
   做成默认关闭的 feature（Kindle 构建不带 Markdown，桌面/工具构建才带），
   这样实际出货二进制立减 9 个名字，锁文件本身不变。
3. **lz4_flex（−2）**：只在 `cre-lib/src/pagination/chunk.rs` 两个调用点
   （compress_prepend_size / decompress_size_prepended），目的是把大文本的常驻
   chunk HTML 压缩以省内存。仓库里已有 flate2/zlib-rs 经 zip 进入依赖图，
   改用 flate2 的快速压缩档位理论上可替代，省 2 个名字；但注释里明说选它是因为
   “fast block compressor”，切换前应在 Kindle 级别设备上实测 chunk 加载延迟与内存，
   不要直接换。
4. **zip（−3）**：EPUB 容器解析，47 处使用。自写 ZIP reader（中央目录 + stored/deflate，
   deflate 走已有的 flate2）技术上可行，但 EPUB 是核心格式且要面对截断/恶意 zip
   （R43 已记录测试缺口），省 3 个名字不值得这个风险面。除非“总数”压倒一切，
   否则保留。
5. **ttf-parser 迁移到 skrifa（−1，已完成，`ae83be5`）**：cre-paint 的轮廓绘制、
   cre-engine-blitz 的 ink bounds 与 MathML 度量/字体名全部改走 skrifa（parley 已在用的
   同一版本），ttf-parser 从依赖图移除。十页 A/B 渲染逐字节一致；详见
   `docs/ENGINE_PORT_NOTES.md` 的 “Font parsing for glyphs”。

### feature 级裁剪（不动直接依赖，关上游开关）

- **blitz-dom `woff`（−3）**：WOFF 是 EPUB 嵌入字体的常见格式之一，
  关了等于这类书的字体回退到系统字体。3 个包换一个格式支持，不建议。
- **blitz-dom `text-transform-icu`（−2）**：关掉后 CSS `text-transform` 对非 ASCII
  （如德语 ß、土耳其 i）行为退化。项目为断行特意保留 ICU 全家桶
  （icu_segmenter/properties 是 blitz-dom 的非可选依赖，约 20 个包，动不了），
  单独为 casemap 的 2 个包冒行为变化不划算。
- **blitz-dom `complex-scripts`、`floats`、`svg`**：complex-scripts 牵动 parley_engine 的
  复杂脚本 shaping（阿拉伯语、印度语系）；svg 则牵动 usvg/svgtypes/png。均为正在用的
  渲染能力，不建议关。
- **image 的格式集**：当前在 cre-book、cre-engine-api、cre-lib、cre-paint 四处重复写着
  png/jpeg/gif/webp/bmp 五格式。逐格式看：gif→gif+color_quant+weezl，
  webp→image-webp(+quick-error 2)，jpeg→zune-jpeg+zune-core，png→png+flate2 链。
  但 resvg 的 `raster-images` 同样带 gif/image-webp/zune-jpeg，删我们这边的格式开关
  **减不了包**。真正值得做的是把这份重复配置集中到 `[workspace.dependencies]`
  （与 regex 的现有做法一致），防漂移。关格式本身只有在“某格式从所有路径消失”时
  才有总数收益，目前不成立。
- **resvg 的 `raster-images`**：Cargo.toml 注释已有实测结论——EPUB 封面常常是
  “SVG 信封里包一张 JPEG”，关掉它封面直接空白。保留。
- **ttf-parser 的 default features**：它默认开着 glyph-names、variable-fonts、
  apple-layout、opentype-layout 全套，而我们的用法只需要基础解析、名称表、
  轮廓与边界。改 `default-features = false` + 显式保留所需项可缩小编译面（包数不变），
  需实测后再定。建议随 ttf-parser 迁移一并处理。
- **vello-cpu（可选，已隔离得很好）**：关着 feature 时它不在默认图里；
  `--all-features` 与默认构建的差集只有 6 个新包
  （anyrender_vello_cpu、vello_cpu、glifo、guillotiere、thiserror×2）。
  它是 `CRE_VELLO_CPU=1` 的实验后端（见 docs/KINDLE.md）。若决定不再要这个后端，
  删掉省 6 个锁文件包；若想保留实验通道，现状已是最低成本。这个取舍需要你定。

### 明确不建议动的（动了伤功能、且多半不减总数）

- **mlua / LuaJIT（−8 的诱惑最大，但不能删）**：cre-lua 的全部存在意义就是与
  KOReader Lua 生态兼容。`module` feature 带入的 mlua_derive 若想去掉、
  改用 mlua-sys 裸 C API，要重写整个 FFI 层（doc/settings/text
  方法集），工程量以周计。bstr/cc/pkg-config/shlex 是 mlua-sys 在
  Linux 上构建 LuaJIT 的构建依赖，随 mlua 一并存在。
- **regex（删不掉）**：workspace 注释已论证保留 Unicode 表的理由——cre-lua 要编译
  读者输入的搜索模式，`\p{Han}` 必须可用、`\w` 必须匹配 CJK，关掉只省 352 KiB
  且静默改变匹配语义。cre-book 的 preprocess 与 cre-lib 的 svg.rs 里另有十余处
  内部正则，它们固然可 hand-roll，但搜索与 Lua checkRegex 是用户可见功能，
  regex 无论如何要留，内部手写纯属增加维护面、总数收益为零。
- **blitz 本体（124 个名字）**：stylo、parley、icu、html5ever/xml5ever、cssparser、
  selectors、taffy、fontique、skrifa 等是 HTML 排版引擎的最小完备集，
  我们通过 cre-engine-api 已把上层与引擎解耦，但目前没有第二个引擎实现。
  任何“去掉 blitz”的讨论本质上是“换排版引擎”项目，不在依赖清理的范畴。
  同理 kurbo/peniko/tiny-skia/anyrender/parley 的直接声明去掉也无意义——
  它们的类型已经泄漏进 cre-engine-api 的公开签名，被 blitz/anyrender 传递带入。
- **jpeg-decoder（−1）**：cre-paint 用它按绘制尺寸做 DCT 缩放解码，
  注释记录了“1443×2048 照片解出 11 MB RGBA 再缩小”的内存问题，
  image 的 zune-jpeg 没有等价 API。删它在 Kindle 上拿内存换 1 个包，不值。
- **anyhow（−1）**：11 个 crate 在用 Result/Context/bail。换 Box<dyn Error> 要动
  29 个文件且丢失上下文链，对“总数”只减 1。建议仅把它集中到 workspace.dependencies
  防版本漂移（现在各 crate 各写 `"1"`，将来谁先升都会静默分叉）。

### resvg 与 usvg 的关系（特别说明）

容易误判的一点：直接删 resvg 声明后 usvg **不会**消失，因为 blitz-dom 的 `svg`
feature 和 blitz-paint 的 anyrender_svg 都依赖 usvg 0.50（这正是 Cargo.toml 注释里
“usvg 已经在图里、我们只多付渲染器本体”的由来）。模拟结果：删 resvg 直接声明只减
2 个名字（resvg、rgb）。要彻底去掉这条线（−13）需要同时关 blitz 的 svg，
并把 SVG-as-image、内联 SVG 文本、pattern 预栅格化（blitz-beta6-workaround-review
的 W2/K3）都搬到 cre-paint 自己实现——W2 已记录在案：anyrender 的 pattern API 到位了，
欠账在我们 tiny-skia 后端缺少 tile 绘制，实现后可删掉 resvg 预栅格化那一半，
但 SVG 文本字体数据库（svg_font_database 直接暴露 resvg::usvg::fontdb 类型）
与封面栅格化仍会把 usvg 留下。**结论：resvg 直接声明 −2 是上限，且值得做的前提是
先在 cre-paint 落地 pattern tile、跑过 fixture 后再谈。**

## 重复版本：7 个名字

| 名字 | 版本 | 谁带的 |
|---|---|---|
| miniz_oxide | 0.8.9 / 0.9.1 | png 0.18（经 fdeflate）/ flate2 |
| roxmltree | 0.20 / 0.21 | simplecss、fontconfig-parser / 我们、fontique、taffy、usvg |
| quick-error | 1.2.3 / 2.0.1 | rusty-fork（proptest dev 链）/ image-webp |
| rand | 0.8 / 0.10 | bumpalo、crossbeam 等 / proptest dev 链 |
| rand_core | 0.6 / 0.10 | rand 0.8 一系 / rand 0.10 |
| syn | 2 / 3 | 老一代 proc-macro 宏 crate / 新一代 |
| synstructure | 0.13 / 0.14 | 旧 derive 宏 / 新 derive 宏 |

本地能消的只有 proptest 链带来的 quick-error 1、rand 0.10 / rand_core 0.10
（dev 口径）。其余全是上游版本节奏问题，`cargo update` 和 pin 都跨不过去。

## 建议的执行顺序（按“收益确定性 / 风险比”）

**第一梯队（零或极低风险，先做）：**

1. 删 cre-book 的 `libc` 死声明（直接声明 −1，锁文件不变）。
2. 两处 `png` 声明改走 `image` 的 PngEncoder（直接声明 −2，锁文件不变）。
3. 把 anyhow、base64、image、png、percent-encoding、roxmltree、url、zip、memmap2 等
   多处重复的版本约束集中到 `[workspace.dependencies]`（防漂移，与 regex 现状一致）。
   顺带把 cre-lib dev 里的 zip 与 cre-epub 的 normal zip 统一写法。

**第二梯队（小额真实收益，需小幅验证）：**

4. ttf-parser：先核 `default-features = false` 后实际需要哪些子 feature；
   进一步把 engine-blitz 的度量/名称查询改到 read-fonts，cre-paint 轮廓改到 skrifa，
   整包去掉 ttf-parser（−1 名，过渲染回归）。
5. lz4_flex 改 flate2：先在真机/模拟 Kindle 环境测 chunk 加载延迟与内存占用，
   达标再换（−2 名）。

**第三梯队（产品/测试策略决策，需要你拍板）：**

6. proptest 是否用确定性伪随机 harness 替代（−18 dev 包）。
7. cre-markdown 改为默认关闭 feature、Kindle 出货不带（真实二进制 −9 名）。
8. vello-cpu 实验后端留还是删（删则 −6 锁文件包，留则维持现状）。
9. blitz-dom 的 woff / text-transform-icu 关不关（各 −3 / −2，换功能退化，不推荐）。

**不做：** 手写 base64/XML/ZIP、为内部正则手写扫描器、删 mlua/regex/blitz、
为减包关 image 格式（无收益）。

## 量化预期

若只做第一、二梯队：直接声明 30 → 约 26 个名字，锁文件 normal+build 口径
277 → 约 274 个名字（ttf-parser、lz4_flex 出图），dev 口径若再处理 proptest
则 292 → 274。再往上每一档都要付出功能代价：comrak 可选化对出货二进制 −9，
woff/text-transform-icu 各 −3/−2，resvg 线 −2（pattern 落地后），
而 blitz 的 124 个名字在换引擎之前不可达。

换个参照系：当前 Kindle 出货实际编译约 232 个外部名字，其中约 124 个来自 blitz
子树、约 30 个来自我们的直接声明、其余为共同传递层。**这个项目的依赖总数由
“用 blitz 做排版引擎”这一个决定主导**，其余所有清理加起来是个位数。
若目标是数量级下降，唯一路径是评估替代引擎或推动 blitz 上游裁 feature；
若目标是把边角收干净，第一梯队半天即可完成。

## 复现方法

```bash
cd ~/src/cre-rust
cargo metadata --format-version 1
cargo tree --target armv7-unknown-linux-gnueabi --edges normal,build,dev -f "{p}" --prefix none | sort -u
cargo tree -d
```

逐项“删除后还剩多少”的模拟即对 resolve 图切边后做可达性计数，本文所有 −N
均由此得出并已逐项复核过独占集合。
