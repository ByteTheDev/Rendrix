# Vendored cosmic-text 0.14.2

This is the published `cosmic-text` 0.14.2 crate from crates.io with the changes below, each
marked `RENDRIX:` in the source. It is wired in through `[patch.crates-io]` in
`engine/Cargo.toml`. The upstream tests, benches, sample fonts and scripts were left out.

1. **Font variations.** `src/glyph_cache.rs` adds `variation_flags(&[(tag, value)])`, which
   registers a set of axis values and returns `CacheKeyFlags` holding its id in bits 16..32, and
   `variations_of(flags)`. Those flags already travel from `Attrs::cache_key_flags` through shaping
   into each glyph's `CacheKey`. So:
   - `src/shape.rs` (`shape_fallback`) shapes with the axes applied to a clone of the rustybuzz face,
     which changes the advances of variable fonts.
   - `src/swash.rs` passes the axes to the swash scaler when rasterising or outlining.
   - `src/attrs.rs` (`Attrs::compatible`) compares the flags, so spans with different variations
     shape separately.

   Rendrix sets the flags from `font-variation-settings` and from `font-weight`, as `wght` (see
   `variation_flags_for` in `rendrix-gfx/src/text.rs`).
2. **Weight matching within a family.** `src/font/fallback/mod.rs` (`default_font_match_key`)
   takes the requested family's face at the closest weight. Upstream only accepted an exact weight
   match. A family with a single face, such as one `@font-face` or a variable font, therefore lost
   bold or light text to another family that had that exact weight.

Test: `rendrix-gfx/src/text.rs`, `variable_fonts_follow_weight_and_variation_settings`.
