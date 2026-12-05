//! Full-text search.
//!
//! `find_text` walks every laid-out chunk's line entries and returns one hit
//! per match, sorted and optionally filtered by direction from the reader's
//! position. It needs the whole book laid out (see `ensure_layout_complete`).

use super::xpointer;
use crate::*;
use anyhow::bail;

impl Document {
    pub fn find_text(&self, query: &str) -> Result<Vec<SearchHit>> {
        self.find_text_with(query, false, false, None)
    }

    pub fn find_text_with(
        &self,
        query: &str,
        case_insensitive: bool,
        pattern_is_regex: bool,
        max_hits: Option<usize>,
    ) -> Result<Vec<SearchHit>> {
        self.find_text_with_search_flags(query, case_insensitive, pattern_is_regex, 0, max_hits)
    }

    pub fn find_text_with_search_flags(
        &self,
        query: &str,
        case_insensitive: bool,
        pattern_is_regex: bool,
        search_flags: i32,
        max_hits: Option<usize>,
    ) -> Result<Vec<SearchHit>> {
        if max_hits.is_some_and(|max_hits| max_hits == 0) {
            return Ok(Vec::new());
        }
        self.find_text_matches(
            query,
            case_insensitive,
            pattern_is_regex,
            search_flags,
            None,
            max_hits,
        )
    }

    pub fn find_text_with_direction(
        &self,
        query: &str,
        case_insensitive: bool,
        pattern_is_regex: bool,
        origin: i32,
        reverse: bool,
        max_hits: Option<usize>,
    ) -> Result<Vec<SearchHit>> {
        self.find_text_with_direction_flags(
            query,
            case_insensitive,
            pattern_is_regex,
            origin,
            reverse,
            0,
            max_hits,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn find_text_with_direction_flags(
        &self,
        query: &str,
        case_insensitive: bool,
        pattern_is_regex: bool,
        origin: i32,
        reverse: bool,
        search_flags: i32,
        max_hits: Option<usize>,
    ) -> Result<Vec<SearchHit>> {
        if max_hits.is_some_and(|max_hits| max_hits == 0) {
            return Ok(Vec::new());
        }
        self.find_text_matches(
            query,
            case_insensitive,
            pattern_is_regex,
            search_flags,
            Some((origin, reverse)),
            max_hits,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn find_text_matches(
        &self,
        query: &str,
        case_insensitive: bool,
        pattern_is_regex: bool,
        search_flags: i32,
        direction: Option<(i32, bool)>,
        max_hits: Option<usize>,
    ) -> Result<Vec<SearchHit>> {
        if query.is_empty() {
            bail!("search query must not be empty");
        }
        if !self.page_table.all_fresh() {
            // A lazily opened book (or one whose background pass is still
            // running) has no lines for its unlaid chunks, and skipping them
            // would silently hide matches.
            bail!("full-text search needs every chunk laid out; call ensure_layout_complete()");
        }

        let literal = !pattern_is_regex || (search_flags & SEARCH_FLAGS_LITERAL) != 0;
        let pattern = if literal {
            regex::escape(query)
        } else if (search_flags & SEARCH_FLAGS_COMMENTS) != 0 {
            format!("(?x){query}")
        } else {
            query.to_string()
        };
        let mut builder = regex::RegexBuilder::new(&pattern);
        builder.case_insensitive(
            case_insensitive || (search_flags & SEARCH_FLAGS_CASE_INSENSITIVE) != 0,
        );
        if (search_flags & SEARCH_FLAGS_DOTALL) != 0 {
            builder.dot_matches_new_line(true);
        }
        if (search_flags & SEARCH_FLAGS_MULTILINE) != 0 {
            builder.multi_line(true);
        }
        let re = builder.build()?;

        let mut hits = Vec::new();
        // The direction filter only depends on the current page, so it can run
        // while pages are walked in reading order instead of over the whole
        // book's hits afterwards. A forward search can then stop once it has
        // the requested number of hits, and a reverse one keeps only the
        // window that survives the final truncation.
        let current_page = self.current_page();
        let reverse = direction.is_some_and(|(_, reverse)| reverse);
        let keep = max_hits.unwrap_or(usize::MAX);
        // Iterate the page list itself rather than indexing it by
        // `page_count()`: the count floors at one so the reader always has a
        // page, while a document with no chunks (supported by the layout via
        // its `count == 0` branches) has an empty list and would index out of
        // bounds here. There is nothing to search in that case.
        for (page_index, meta) in self.page_table.pages_iter().enumerate() {
            let page = page_index + 1;
            if let Some((origin, _)) = direction {
                let before_origin = if origin == -1 {
                    page <= current_page
                } else {
                    page >= current_page
                };
                let keep_page = if reverse {
                    !before_origin
                } else {
                    before_origin
                };
                if !keep_page {
                    // Pages only move forward in reading order, so a page past
                    // the origin that the filter drops ends the scan.
                    if page > current_page {
                        break;
                    }
                    continue;
                }
            }
            let chunk_index = meta.chunk();
            let line_base = self.page_table.line_base(chunk_index);
            let snapshot = self.page_snapshot_boxes(page)?;
            let mut page_text = String::new();
            let mut spans = Vec::with_capacity(snapshot.len());
            for line in &snapshot {
                if !page_text.is_empty() {
                    page_text.push('\n');
                }
                let start = page_text.len();
                page_text.push_str(&line.text);
                spans.push((
                    line.global_line,
                    start,
                    page_text.len(),
                    TextBox {
                        text: line.text.clone(),
                        page,
                        x: line.x,
                        y: line.y,
                        width: line.width,
                        height: line.height,
                    },
                ));
            }

            for mat in re.find_iter(&page_text) {
                let start = mat.start();
                let end = mat.end();
                if start == end {
                    continue;
                }

                let Some(start_index) = spans.iter().position(|(_, span_start, span_end, _)| {
                    start >= *span_start && start < *span_end
                }) else {
                    continue;
                };
                let last = end - 1;
                let Some(end_index) = spans.iter().position(|(_, span_start, span_end, _)| {
                    last >= *span_start && last < *span_end
                }) else {
                    continue;
                };

                let (start_line_index, start_span, _, _) = &spans[start_index];
                let (end_line_index, end_span, _, end_box) = &spans[end_index];
                let local_start = start - start_span;
                let local_end = (end - end_span).min(end_box.text.len());
                let Some(local_start_line) = start_line_index.checked_sub(line_base) else {
                    continue;
                };
                let Some(local_end_line) = end_line_index.checked_sub(line_base) else {
                    continue;
                };

                let Ok((start_position, end_position)) =
                    self.with_active_chunk(chunk_index, |active| {
                        let root = active.doc.root_element();
                        let start_position = xpointer::position_for_line_offset(
                            root,
                            &active.layout_maps,
                            &active.lines[local_start_line],
                            local_start,
                        )?;
                        let end_position = xpointer::position_for_line_offset(
                            root,
                            &active.layout_maps,
                            &active.lines[local_end_line],
                            local_end,
                        )
                        .ok();
                        Ok((start_position, end_position))
                    })
                else {
                    continue;
                };

                let hit = SearchHit {
                    page,
                    xpointer_range: XPointerRange {
                        start: start_position,
                        end: end_position,
                        id: None,
                    },
                    rects: spans[start_index..=end_index]
                        .iter()
                        .map(|(_, _, _, text_box)| text_box.clone())
                        .collect(),
                };
                if reverse {
                    // Keep the last `keep` hits of reading order: reversing
                    // them puts exactly what truncating the full result kept.
                    hits.push(hit);
                    if hits.len() > keep {
                        hits.remove(0);
                    }
                } else {
                    hits.push(hit);
                    if hits.len() >= keep {
                        return Ok(hits);
                    }
                }
            }
        }
        if reverse {
            hits.reverse();
        }
        Ok(hits)
    }
}
