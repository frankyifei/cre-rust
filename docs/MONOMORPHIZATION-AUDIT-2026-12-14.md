# cre-rust 单态化审计（2026-12-14）

对象：`target/release/libcre_lua.so`（host x86-64 release，HEAD `ae83be5` 之后的构建）。
方法：`nm --defined-only --size-sort -S` 取全部 text 符号，按 Rust v0 mangling 解析出
“定义 crate”和“实例化 crate”，按符号尺寸汇总；再用去掉尾部实例化 crate 的符号“形状”
统计同一份泛型代码在多少个 crate 里各生成了一份。脚本在会话 outputs（`mono_v2.py`、
`mono_shapes.py`），命令见文末。

口径与局限：

- 只统计符号表里的函数尺寸，不含数据段；函数被拆成 hot/cold 片段时会分别计数。
- “实例化 crate”取符号里最后一个 crate 引用；当函数签名以另一个 crate 的类型结尾时
  可能误判（例如 taffy 的部分实例被记到 core 名下），所以按 crate 的明细有少量噪声，
  总量与“定义 crate”口径不受影响。
- “额外副本”= 同一形状的总字节减去最大一份，是上限：相同形状在不同优化上下文里
  生成的机器码未必逐字节相同。
- Kindle 的 `.so` 是 strip 过的，无法按符号拆分；这里用 host 构建看构成，armv7 的
  绝对数值不同，但各部分的相对关系一致。

## 总览

| 指标 | 数值 |
|---|---:|
| `.text` 总尺寸 | 16,361 KiB |
| 能归属到某个定义 crate 的符号 | 16,337 KiB（99.9%） |
| 实例落在定义 crate 之外的字节（跨 crate 单态化） | **9,623 KiB（58.8%）** |
| 同一符号形状在 >1 个 crate 中出现的字节 | 8,392 KiB |
| 其中“额外副本”（除最大一份外） | **4,045 KiB（24.7%）** |

按类别（跨 crate 字节）：

| 类别 | 跨 crate 字节 |
|---|---:|
| std / core / alloc | 3,882 KiB |
| 排版引擎与样式（stylo、blitz、html5ever、taffy 等） | 2,623 KiB |
| 图片解码器（image-webp、zune-jpeg、image、png、gif） | 1,276 KiB |
| hashbrown / smallvec 等通用容器 | 677 KiB |
| 字体与文本（read-fonts、skrifa、parley、fontique、harfrust） | 468 KiB |
| 正则（regex、regex-automata、aho-corasick、memchr） | 221 KiB |
| 本仓库 workspace crate | 140 KiB |
| 其余 | 336 KiB |

## 按定义 crate 的明细

`cross` = 实例落在别的 crate 的字节；`self` = 定义 crate 自己实例化的字节；
`crates` = 出现该 crate 代码的其他 crate 数。按 `cross` 降序，列到 ≥20 KiB。

| 定义 crate | cross | total | self | crates | 主要实例化方（KiB） |
|---|---:|---:|---:|---:|---|
| core | 2908 | 3045 | 138 | 99 | style:891, blitz_dom:537, alloc:242, cre_lib:175, cre_lua:118, usvg:104 |
| style (stylo) | 1370 | 3028 | 1658 | 15 | core:610, alloc:440, blitz_dom:260, cssparser:23, selectors:13 |
| alloc | 773 | 786 | 13 | 93 | core:171, style:110, blitz_dom:82, cre_lib:48, blitz_html:19 |
| image_webp | 548 | 634 | 86 | 7 | image:97, resvg:96, cre_book:95, anyrender_svg:95, cre_engine_api:95, blitz_dom:68 |
| taffy | 490 | 516 | 26 | 3 | blitz_dom:318, core:156, stylo_taffy:17 |
| hashbrown | 413 | 414 | 1 | 33 | std:69, core:63, blitz_dom:61, cre_lib:44, rustc_hash:20 |
| zune_jpeg | 353 | 399 | 46 | 7 | image:108, resvg:89, cre_engine_api:39, anyrender_svg:39, cre_book:38, blitz_dom:37 |
| smallvec | 235 | 235 | 0 | 26 | core:98, blitz_dom:37, style:34, cre_lib:11, skrifa:10 |
| image | 217 | 247 | 30 | 6 | blitz_dom:53, core:40, cre_book:39, cre_engine_api:39, anyrender_svg:38 |
| std | 200 | 342 | 142 | 38 | core:40, jpeg_decoder:30, cre_lib:27, blitz_dom:20, read_fonts:11 |
| cssparser | 192 | 213 | 21 | 6 | style_traits:148, core:21, style:18 |
| read_fonts | 160 | 477 | 317 | 8 | skrifa:66, font_types:36, usvg:16, harfrust:15, core:13, blitz_dom:13 |
| html5ever | 138 | 147 | 9 | 2 | blitz_html:136 |
| memchr_n | 135 | 163 | 28 | 2 | fearless_simd:68, core:67 |
| parley | 117 | 126 | 9 | 4 | blitz_dom:83, cre_lib:22, core:11 |
| style_traits | 96 | 96 | 0 | 4 | alloc:43, style:30, core:21 |
| cre_lib | 92 | 326 | 234 | 4 | cre_engine_blitz:42, cre_lua:34, cre_engine_api:15 |
| selectors | 81 | 88 | 7 | 6 | blitz_dom:34, style:32, core:8 |
| blitz_paint | 73 | 114 | 41 | 3 | cre_lib:63, style:8 |
| png | 60 | 98 | 38 | 7 | cre_engine_api:21, tiny_skia:8, blitz_dom:8, anyrender_svg:7, image:7 |
| blitz_dom | 53 | 456 | 403 | 9 | style:19, taffy:10, stylo_taffy:8, blitz_traits:8 |
| jpeg_decoder | 47 | 82 | 36 | 2 | cre_paint:45 |
| skrifa | 44 | 246 | 202 | 7 | read_fonts:23, parley_engine:5, blitz_dom:4, cre_engine_blitz:3 |
| xml5ever | 43 | 47 | 4 | 2 | blitz_html:40 |
| usvg | 42 | 342 | 300 | 7 | core:29, svgtypes:5, read_fonts:4 |
| regex_automata | 37 | 275 | 239 | 5 | core:16, regex_syntax:8, cre_lib:4, cre_book:3 |
| servo_arc | 34 | 34 | 0 | 6 | style:18, core:14 |
| harfrust | 33 | 443 | 410 | 3 | read_fonts:17, core:14 |
| brotli_decompressor | 32 | 43 | 11 | 2 | wuff:32 |
| fontconfig_parser | 31 | 62 | 31 | 3 | fontdb:14, std:10, core:7 |
| anyhow | 31 | 32 | 2 | 8 | cre_lib:8, cre_fb2:6, cre_lua:5, cre_epub:4 |
| parley_engine | 28 | 48 | 20 | 2 | blitz_dom:17 |
| icu_segmenter | 27 | 39 | 13 | 5 | parley_engine:13, core:6, blitz_dom:5 |
| cre_book | 23 | 145 | 122 | 3 | cre_lua:22 |
| tendril | 23 | 26 | 3 | 5 | blitz_html:19 |
| zip | 21 | 24 | 3 | 3 | cre_epub:16 |
| imagesize | 19 | 21 | 2 | 1 | core:19 |
| aho_corasick | 18 | 148 | 130 | 2 | core:11, regex_automata:7 |
| regex_syntax | 17 | 177 | 160 | 3 | core:16 |
| svgtypes | 16 | 46 | 30 | 1 | core:16 |
| gif | 16 | 22 | 6 | 7 | resvg:6, image:4, cre_book:3 |
| thin_vec | 15 | 15 | 0 | 4 | style:7, blitz_dom:7 |
| fontique | 14 | 45 | 32 | 6 | blitz_dom:5, parley:2, parley_engine:2 |
| zune_core | 13 | 13 | 0 | 7 | 各消费者各 1–2 |
| fdeflate | 13 | 32 | 19 | 2 | blitz_dom:7, cre_engine_api:7 |
| flate2 | 10 | 11 | 1 | 6 | usvg:6, cre_engine_api:2 |

更小的（<10 KiB）：roxmltree、cre_engine_blitz、memchr、cre_pdb、stylo_taffy、
icu_casemap、rayon_core、data_url、cre_epub、indexmap、regex、lz4_flex、url、kurbo、
comrak 等，合计约 150 KiB。`comrak` 的 total 是 234 KiB，但几乎全部（231 KiB）在自己
crate 内，跨 crate 只有 4 KiB。

## 图片解码器：被复制了多少份

这是“webp 为什么大”的完整答案，也是唯一一组纯粹由重复造成的明显浪费。

| 格式 | 总字节 | 份数 | 额外副本 | 主要函数（份数，总量/额外） |
|---|---:|---:|---:|---|
| image-webp | 634 KiB | 7 | 455 KiB | VP8 解码器 x7（269K/221K）、VP8L lossless x7（197K/164K）、WebP 容器 x6–7 |
| zune-jpeg | 399 KiB | 7 | 247 KiB | 解码主循环 x6（171K/139K）、YUV/upsample x7（121K/79K） |
| image（通用层） | 247 KiB | 6 | 144 KiB | ImageReader/解码分发，5 份 × 5 个函数 |
| png | 98 KiB | 7 | 33 KiB | 解码器/编码器 6–7 份 |
| gif | 22 KiB | 8 | 9 KiB | 很小，可以忽略 |
| jpeg-decoder（cre-paint 专用） | 82 KiB | 3 | 7 KiB | cre_paint:45K 一份为主 |

实例化方（image-webp / zune-jpeg 相同）：`image` 自己、`resvg`、`anyrender_svg`、
`blitz_dom`、`cre_book`、`cre_engine_api`，以及 `image-webp`/`zune-jpeg` 自身。
`cre_paint` 不在列表里，因为它走的是 `image::load_from_memory`（非泛型入口，代码只
在 `image` crate 内实例化一次），这是避免副本的正确姿势。

## 结论与可选方向

1. **单态化占 `.text` 的近六成（9.6 MB），其中约四分之一（4.0 MB）是同一形状的
   重复副本。** 这是 Rust 泛型 + 无 LTO/ICF 的默认结果，不是 bug。
2. **最大头是 std/core/alloc（3.9 MB）与 stylo/taffy（2.6 MB）**，属于语言与上游
   架构的固有成本；除非在链接期做 ICF/LTO，否则本地代码改动动不了。
3. **图片解码器（1.28 MB）是最明确的“可避免”集群**：`image` 的 reader API 对
   `R: Read` 泛型，每个消费者用自己的 reader 类型各生成一份。我们自己的
   cre_book / cre_engine_api 各贡献约 130–150 KiB 的副本；把“只取尺寸”的探测收敛到
   一个非泛型 helper（像 cre_paint 那样走 `load_from_memory` 路径）可去掉 1–2 份。
4. **字体栈**（read-fonts/skrifa/parley/fontique）跨 crate 约 468 KiB；read-fonts
   在 8 个 crate 里都有实例，但单份不大。
5. **本仓库自己的 crate 只贡献 140 KiB**，泛型面很小；没有需要重构的内部 API。
6. 链接期 ICF 可以把“同形状”副本合并，host 上限约 4 MB；但设备工具链是 GNU ld
   (bfd)，没有 `--icf`，ThinLTO 只能合并一部分。项目此前已决定不做体积优化
   （`project_cre_rust_size_pass_reverted`），这里只作为事实记录。

## 复现

```bash
cd ~/src/cre-rust
cargo build --release -p cre-lua           # 生成 target/release/libcre_lua.so
cargo metadata --format-version 1 > /tmp/meta.json
python3 mono_v2.py target/release/libcre_lua.so /tmp/meta.json      # 按 crate
python3 mono_shapes.py target/release/libcre_lua.so /tmp/meta.json  # 按形状
python3 mono_top.py target/release/libcre_lua.so /tmp/meta.json image_webp zune_jpeg core
```

（三个脚本是本次审计用的临时工具，逻辑是解析 v0 mangling：第一个 crate 引用为定义
crate，最后一个为实例化 crate；去掉尾部实例化引用得到“形状”。）
