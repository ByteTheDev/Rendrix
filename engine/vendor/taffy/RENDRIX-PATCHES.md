# Vendored Taffy 0.9.2

This is the published `taffy` 0.9.2 crate from crates.io with one change. It is wired in through
`[patch.crates-io]` in `engine/Cargo.toml`.

`src/tree/cache.rs`, `Cache::get` for `RunMode::PerformLayout`: a cached final layout is reused
only when the known dimensions match exactly. The published crate also reused an entry when the
requested known size merely equalled the size it had computed, which kept child layouts that had
been solved for different inputs. For example, a `max-width` flex column inside a block inside a
flex container laid its `width: 100%` children out against the wrong width. Taffy 0.10 and later
match exactly as well. Remove this vendored copy when upgrading past 0.9.

Test: `engine/crates/rendrix-core/tests/paint_gaps.rs`,
`max_width_flex_column_children_resolve_percent_against_it`.
