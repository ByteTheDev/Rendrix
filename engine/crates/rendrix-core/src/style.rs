//! Style resolution for the DOM: stylesheet collection, restyling, transitions and keyframe animations.

use crate::Engine;
use rendrix_css::animation::{interpolate_property, property_differs, sample_animation, ANIMATABLE};
use rendrix_css::parser::{MediaQueryList, Rule};
use rendrix_css::{compute_style, compute_style_shared, with_container_basis, ComputedStyle, ContainerInfo, ContainerType, MediaContext, Origin, PseudoElement, RuleSet, StyleCache, StyleContext, TimingFunction};
use rendrix_dom::{ElRef, NodeId, NodeKind};
use std::sync::Arc;

#[derive(Clone)]
pub struct ActiveTransition {
    pub prop: &'static str,
    /// The effective (possibly mid-transition) style when the transition started.
    pub from: Arc<ComputedStyle>,
    pub auto_target: Option<f32>,
    pub start: f64,
    pub duration: f32,
    pub delay: f32,
    pub timing: TimingFunction,
}

pub struct ActiveAnimation {
    pub name: String,
    pub spec_index: usize,
    pub finished: bool,
    pub start: f64,
}

/// Elements a restyle must cover before other threads help, so that small updates do not pay for
/// wakeups. Provisional: not yet tuned with `examples/pipeline_bench.rs`.
const PARALLEL_STYLE_MIN: usize = 512;

/// What computing styles reads. Nothing in it changes while subtrees are computed.
struct StyleView<'a> {
    doc: &'a rendrix_dom::Document,
    rules: &'a RuleSet,
    styles: &'a [Option<Arc<ComputedStyle>>],
    pseudo: &'a std::collections::HashMap<(NodeId, bool), Arc<ComputedStyle>>,
    sc: &'a StyleContext,
    shallow: bool,
}

/// One element's new style, not stored yet.
struct Restyled {
    id: NodeId,
    /// The element's previous style object if nothing changed.
    style: Arc<ComputedStyle>,
    changed: bool,
    /// The change can move boxes.
    layout: bool,
    /// `::before` and `::after`, where they differ from the stored ones.
    before: Option<Option<Arc<ComputedStyle>>>,
    after: Option<Option<Arc<ComputedStyle>>>,
}

impl StyleView<'_> {
    /// Compute one node, append it to `done` and its children to `next`, last child first: popping
    /// from the end walks the tree in document order.
    fn compute(&self, id: NodeId, parent: Option<&Arc<ComputedStyle>>, cache: &mut StyleCache, done: &mut Vec<Restyled>, next: &mut Vec<(NodeId, Option<Arc<ComputedStyle>>)>) {
        let first = next.len();
        match &self.doc.node(id).kind {
            NodeKind::Document => next.extend(self.doc.children(id).map(|k| (k, None))),
            NodeKind::Element(data) => {
                let el = ElRef::new(self.doc, id);
                let new = compute_style_shared(&el, self.rules, &data.inline_style, parent, self.sc, None, cache).expect("an element always has a style");
                let pseudo = |which, key, cache: &mut StyleCache| {
                    let fresh = compute_style_shared(&el, self.rules, &[], Some(&new), self.sc, Some(which), cache).filter(|s| s.content.is_some());
                    (fresh.as_deref() != self.pseudo.get(&(id, key)).map(|s| &**s)).then_some(fresh)
                };
                let before = pseudo(PseudoElement::Before, true, cache);
                let after = pseudo(PseudoElement::After, false, cache);
                let old = self.styles.get(id as usize).and_then(|s| s.as_ref());
                let changed = !old.is_some_and(|o| Arc::ptr_eq(o, &new) || **o == *new);
                let layout = changed && !old.is_some_and(|o| o.layout_eq(&new));
                // Keep the old object when nothing changed so cached comparisons stay cheap.
                let style = if changed { new } else { old.cloned().unwrap_or(new) };
                let skip = |k: NodeId| self.shallow && !changed && self.styles.get(k as usize).is_some_and(|s| s.is_some());
                let element = |k: NodeId| matches!(self.doc.node(k).kind, NodeKind::Element(_));
                next.extend(self.doc.children(id).filter(|k| element(*k) && !skip(*k)).map(|k| (k, Some(style.clone()))));
                done.push(Restyled { id, style, changed, layout, before, after });
            }
            _ => {}
        }
        next[first..].reverse();
    }
}

#[derive(Default)]
pub struct AnimState {
    pub transitions: Vec<ActiveTransition>,
    pub animations: Vec<ActiveAnimation>,
}

impl Engine {
    pub fn media_context(&self) -> MediaContext {
        MediaContext { width: self.viewport.0, height: self.viewport.1, dpr: self.scale, dark: self.dark, reduced_motion: self.reduced_motion }
    }

    /// Rebuild the map of container sizes from the most recent layout. Nested
    /// containers overwrite their ancestors, so descendants see the nearest one.
    pub fn refresh_container_sizes(&mut self) {
        use rendrix_layout::{BoxLayout, LayoutNode};
        let mut map = std::collections::HashMap::new();
        fn walk(
            n: &LayoutNode,
            boxes: &rendrix_layout::IdMap<BoxLayout>,
            map: &mut std::collections::HashMap<u64, ContainerInfo>,
            outer: Option<&ContainerInfo>,
        ) {
            let own = match (n.style.container_type, boxes.get(&n.id)) {
                (ContainerType::Normal, _) | (_, None) => None,
                (kind, Some(b)) => {
                    let content_w = (b.width - b.border[1] - b.border[3] - b.padding[1] - b.padding[3]).max(0.0);
                    let content_h = (b.height - b.border[0] - b.border[2] - b.padding[0] - b.padding[2]).max(0.0);
                    Some(ContainerInfo {
                        name: n.style.container_name.as_deref().unwrap_or("").to_string(),
                        width: b.width,
                        height: b.height,
                        unit_width: Some(content_w),
                        unit_height: if matches!(kind, ContainerType::Size) { Some(content_h) } else { outer.and_then(|o| o.unit_height) },
                    })
                }
            };
            let current = own.as_ref().or(outer);
            if let Some(info) = current {
                map.insert(n.id, info.clone());
            }
            for c in &n.children {
                walk(c, boxes, map, current);
            }
        }
        if let Some(tree) = &self.layout_tree {
            walk(tree, &self.layout_result.boxes, &mut map, None);
        }
        self.container_sizes = Arc::new(map);
    }

    pub fn style_context(&self) -> StyleContext {
        StyleContext {
            viewport_w: self.viewport.0,
            viewport_h: self.viewport.1,
            root_font_size: 16.0,
            safe_area: self.safe_area,
            keyboard_h: self.keyboard_h,
            container_sizes: self.container_sizes.clone(),
            container_basis: (None, None),
            dark: self.dark,
            custom_overrides: None,
        }
    }

    /// Re-collect `<style>` and `<link rel=stylesheet>` sheets when they or the media context changed.
    /// Returns true when the rule set was rebuilt (all styles are then stale).
    ///
    /// P2: stylesheets are parsed once per content hash (`parse_cached`; UA sheet once via
    /// `ua_sheet`). A rebuild caused only by a media-context change re-filters cached rules
    /// instead of re-tokenising anything.
    pub(crate) fn refresh_rules(&mut self) -> bool {
        let media = self.media_context();
        let media_sig = (media.width.to_bits(), media.height.to_bits(), media.dpr.to_bits(), media.dark, media.reduced_motion);
        if !self.doc.sheets_dirty && !self.rules_dirty && self.rules_media_sig == Some(media_sig) {
            return false;
        }
        self.doc.sheets_dirty = false;
        self.rules_dirty = false;
        self.rules_media_sig = Some(media_sig);
        let mut rules = RuleSet::new();
        rules.add_stylesheet(&rendrix_css::parser::ua_sheet(), Origin::UserAgent, &media);
        let root = self.doc.root();
        // `@import` resolution against bundled assets (cycle-guarded, depth-capped).
        // `base` scopes relative URLs (e.g. the `href` of a `<link>` sheet).
        fn add_css(engine: &mut Engine, rules: &mut RuleSet, css: &str, media: &MediaContext, base: Option<&str>, depth: usize, visited: &mut std::collections::HashSet<String>) {
            if depth > 8 {
                return;
            }
            let sheet = rendrix_css::parser::parse_cached(css);
            // Partition: imports splice in place (recursively), everything else indexes.
            let mut rest = Vec::new();
            for rule in &sheet.rules {
                if let Rule::Import(url, mq) = rule {
                    if !mq.trim().is_empty() && mq.to_ascii_lowercase() != "all" {
                        // Gate on the import's media query (best-effort; unknown media = apply).
                        let list = MediaQueryList::parse(mq);
                        // `matches` needs a full context; reuse the current one.
                        if !list.matches(media) {
                            continue;
                        }
                    }
                    let key = resolve_import_key(url, base);
                    if !visited.insert(key.clone()) {
                        continue;
                    }
                    if let Some(bytes) = engine.assets.read(&key) {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        let nested_base = base_dir(&key);
                        add_css(engine, rules, &text, media, nested_base.as_deref(), depth + 1, visited);
                    } else if let Some(bytes) = engine.assets.read(url) {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        add_css(engine, rules, &text, media, base, depth + 1, visited);
                    }
                } else {
                    rest.push(rule.clone());
                }
            }
            if !rest.is_empty() {
                // CSS resolves `url()` against the stylesheet that contains it, so a sheet in
                // a sub-folder (`ui/theme.css` → `url(../fonts/x.woff)`) must be rebased to a
                // bundle-root key before its rules join the document's rule set.
                if let Some(b) = base.filter(|b| !b.is_empty()) {
                    rest = rest.into_iter().map(|r| rebase_rule(r, b)).collect();
                }
                let tmp = rendrix_css::parser::Stylesheet { rules: rest };
                rules.add_stylesheet(&tmp, Origin::Author, media);
            }
        }
        fn rebase_rule(rule: Rule, base: &str) -> Rule {
            use rendrix_css::parser::FontFace;
            let fix = |decls: Vec<rendrix_css::Declaration>| -> Vec<rendrix_css::Declaration> {
                decls
                    .into_iter()
                    .map(|mut d| {
                        if d.value.contains("url(") {
                            d.value = rebase_urls(&d.value, base);
                        }
                        d
                    })
                    .collect()
            };
            match rule {
                Rule::Style(mut sr) => {
                    sr.declarations = fix(sr.declarations);
                    Rule::Style(sr)
                }
                Rule::FontFace(f) => Rule::FontFace(FontFace { src: rebase_urls(&f.src, base), ..f }),
                Rule::Media(q, rs) => Rule::Media(q, rs.into_iter().map(|r| rebase_rule(r, base)).collect()),
                Rule::Supports(c, rs) => Rule::Supports(c, rs.into_iter().map(|r| rebase_rule(r, base)).collect()),
                Rule::Layer(n, rs) => Rule::Layer(n, rs.into_iter().map(|r| rebase_rule(r, base)).collect()),
                Rule::Container(n, q, rs) => Rule::Container(n, q, rs.into_iter().map(|r| rebase_rule(r, base)).collect()),
                Rule::Keyframes(mut k) => {
                    k.frames = k.frames.into_iter().map(|(o, d)| (o, fix(d))).collect();
                    Rule::Keyframes(k)
                }
                other => other,
            }
        }
        fn base_dir(path: &str) -> Option<String> {
            match path.rfind('/') {
                Some(i) => Some(path[..i].to_string()),
                None => None,
            }
        }
        fn resolve_import_key(url: &str, base: Option<&str>) -> String {
            let mut u = url.trim().to_string();
            // Strip query/fragment for bundled-asset lookup.
            if let Some(i) = u.find(['?', '#']) {
                u.truncate(i);
            }
            while u.starts_with("./") {
                u = u[2..].to_string();
            }
            if u.starts_with('/') {
                u = u[1..].to_string();
            }
            if u.contains("://") || u.starts_with("data:") {
                return u;
            }
            if let Some(b) = base {
                if !b.is_empty() {
                    return normalize_asset_path(&format!("{}/{}", b.trim_end_matches('/'), u));
                }
            }
            normalize_asset_path(&u)
        }
        for n in self.doc.depth_first(root) {
            match self.doc.tag(n) {
                Some("style") => {
                    let css = self.doc.text_content(n);
                    let mut visited = std::collections::HashSet::new();
                    // Borrow-split: `add_css` needs `&mut Engine` but we hold
                    // `&mut self` already — call inline via a local reborrow.
                    // (Nested function takes `&mut Engine`; `self` coerces.)
                    add_css(&mut *self, &mut rules, &css, &media, None, 0, &mut visited);
                }
                Some("link") => {
                    let is_sheet = self.doc.get_attr(n, "rel").is_some_and(|r| r.eq_ignore_ascii_case("stylesheet"));
                    if is_sheet {
                        if let Some(href) = self.doc.get_attr(n, "href").map(|h| h.to_string()) {
                            if let Some(bytes) = self.assets.read(&href) {
                                let css = String::from_utf8_lossy(&bytes).into_owned();
                                let mut visited = std::collections::HashSet::new();
                                visited.insert(href.clone());
                                let base = base_dir(&href);
                                add_css(&mut *self, &mut rules, &css, &media, base.as_deref(), 0, &mut visited);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for sheet in self.adopted_sheets.clone() {
            let mut visited = std::collections::HashSet::new();
            add_css(&mut *self, &mut rules, &sheet, &media, None, 0, &mut visited);
        }
        // Register @font-face fonts that point at bundled assets.
        let faces = rules.font_faces.clone();
        for f in faces {
            let key = format!("{}|{}|{:?}|{}", f.src, f.family, f.weight, f.italic);
            if !self.loaded_fonts.insert(key) {
                continue;
            }
            // `src` may list fallbacks (`url(a.woff2) format("woff2"), url(a.ttf)`): use the
            // first one that exists in the bundle.
            for part in rendrix_css::values::split_commas(&f.src) {
                if let Some(url) = extract_url(&part) {
                    if let Some(bytes) = self.assets.read(&url) {
                        self.text.borrow_mut().load_font_face(bytes, &f.family, f.weight, f.italic);
                        break;
                    }
                }
            }
        }
        self.rules = rules;
        true
    }

    /// Recompute styles for dirty subtrees (or everything).
    /// Returns whether any computed style actually changed.
    pub(crate) fn restyle(&mut self, all: bool, roots: Vec<NodeId>, state_roots: Vec<NodeId>) -> bool {
        self.style_changed = all;
        self.style_layout_changed = false;
        let sc = self.style_context();
        let cap = self.doc_capacity();
        if self.styles.len() < cap {
            self.styles.resize(cap + 64, None);
        }
        let start_nodes: Vec<NodeId> = if all {
            vec![self.doc.root()]
        } else {
            let mut v = roots;
            v.retain(|n| self.doc.is_alive(*n) && self.doc.is_connected(*n));
            // Drop roots nested inside other dirty roots.
            let set: std::collections::HashSet<NodeId> = v.iter().copied().collect();
            v.into_iter()
                .filter(|n| {
                    let mut p = self.doc.parent(*n);
                    while let Some(q) = p {
                        if set.contains(&q) {
                            return false;
                        }
                        p = self.doc.parent(q);
                    }
                    true
                })
                .collect()
        };
        // P5: the covered set is only consulted for state roots; skip the O(n) scan when
        // there is nothing to check it against.
        let covered: Option<std::collections::HashSet<NodeId>> = if !all && !state_roots.is_empty() {
            Some(start_nodes.iter().flat_map(|n| self.doc.depth_first(*n)).collect())
        } else {
            None
        };
        for start in start_nodes {
            let parent_style = self.doc.parent(start).and_then(|p| self.styles.get(p as usize).cloned().flatten());
            self.restyle_subtree(start, parent_style, &sc, false);
        }
        // Interaction-state changes: restyle the element itself; descend only where something changed.
        if !all {
            for n in state_roots {
                if covered.as_ref().is_some_and(|c| c.contains(&n)) || !self.doc.is_alive(n) || self.doc.element(n).is_none() || !self.doc.is_connected(n) {
                    continue;
                }
                let parent_style = self.doc.parent(n).and_then(|p| self.styles.get(p as usize).cloned().flatten());
                self.restyle_subtree(n, parent_style, &sc, !(self.rules.state_deps_nonlocal || self.rules.structural_deps));
            }
        }
        self.style_changed
    }

    /// Restyle `start` and everything below it. `shallow` leaves out children of elements whose
    /// style came out unchanged.
    ///
    /// Styles are computed first, from data nothing writes meanwhile, and stored afterwards on this
    /// thread in an order that does not depend on how the work was split. An element needs only its
    /// parent's style, so disjoint subtrees are independent and large ones are computed in parallel.
    fn restyle_subtree(&mut self, start: NodeId, parent_style: Option<Arc<ComputedStyle>>, sc: &StyleContext, shallow: bool) {
        let view = StyleView { doc: &self.doc, rules: &self.rules, styles: &self.styles, pseudo: &self.pseudo, sc, shallow };
        let mut done = Vec::new();
        let mut cache = StyleCache::default();
        let mut front = vec![(start, parent_style)];
        // Counting stops at the threshold, so a small restyle pays for a few nodes only.
        let parallel = self.threads > 1 && !shallow && self.doc.walk(start).take(PARALLEL_STYLE_MIN).count() == PARALLEL_STYLE_MIN;
        if !parallel {
            while let Some((id, parent)) = front.pop() {
                view.compute(id, parent.as_ref(), &mut cache, &mut done, &mut front);
            }
            (self.stats.style_shared, self.stats.style_computed) = (self.stats.style_shared + cache.hits, self.stats.style_computed + cache.misses);
            self.store_styles(done);
            return;
        }
        // Widen level by level until there are enough subtrees to hand out.
        while !front.is_empty() && front.len() < self.threads * 16 {
            for (id, parent) in std::mem::take(&mut front) {
                view.compute(id, parent.as_ref(), &mut cache, &mut done, &mut front);
            }
        }
        // Several pieces per thread level out subtrees of different sizes; each piece keeps its own
        // cache, so no style is shared under a lock.
        let grain = front.len().div_ceil(self.threads * 8).max(1);
        let parts = rendrix_sched::pool().map(front.len().div_ceil(grain), 1, self.threads, |piece| {
            let mut cache = StyleCache::default();
            let mut done = Vec::new();
            let mut stack = Vec::new();
            for root in &front[piece * grain..((piece + 1) * grain).min(front.len())] {
                stack.push(root.clone());
                while let Some((id, parent)) = stack.pop() {
                    view.compute(id, parent.as_ref(), &mut cache, &mut done, &mut stack);
                }
            }
            (done, cache.hits, cache.misses)
        });
        self.stats.style_shared += cache.hits + parts.iter().map(|p| p.1).sum::<u64>();
        self.stats.style_computed += cache.misses + parts.iter().map(|p| p.2).sum::<u64>();
        self.store_styles(done);
        for (done, ..) in parts {
            self.store_styles(done);
        }
    }

    /// Put computed styles in place, parents before their children.
    fn store_styles(&mut self, done: Vec<Restyled>) {
        for r in done {
            for (key, fresh) in [(true, r.before), (false, r.after)] {
                let Some(fresh) = fresh else { continue };
                self.style_changed = true;
                // Generated boxes affect layout; be conservative.
                self.style_layout_changed = true;
                let prev = match fresh {
                    Some(s) => {
                        self.count_style_features(&s);
                        self.pseudo.insert((r.id, key), s)
                    }
                    None => self.pseudo.remove(&(r.id, key)),
                };
                self.retire_style_features(prev.as_deref());
            }
            let slot = r.id as usize;
            let old = if r.changed { self.styles[slot].replace(r.style.clone()) } else { self.styles[slot].clone() };
            if r.changed {
                self.style_changed = true;
                self.style_layout_changed |= r.layout;
                self.retire_style_features(old.as_deref());
                self.count_style_features(&r.style);
            }
            self.update_motion(r.id, old.as_ref(), &r.style);
        }
    }

    /// Start transitions / animations implied by the change from `old` to `new`.
    fn update_motion(&mut self, id: NodeId, old: Option<&Arc<ComputedStyle>>, new: &Arc<ComputedStyle>) {
        let has_any = !new.transitions.is_empty() || !new.animations.is_empty() || self.anim.contains_key(&id);
        if !has_any {
            return;
        }
        let now = self.now;
        // Effective style before this change, so interrupted transitions restart from where they were.
        let before_effective = old.map(|o| self.effective_from(id, o, now));
        let has_keyframes: Vec<bool> = new.animations.iter().map(|s| self.rules.keyframes.contains_key(&s.name)).collect();
        let state = self.anim.entry(id).or_default();

        if let (Some(old), Some(before)) = (old, before_effective) {
            for t in &new.transitions {
                if t.duration <= 0.0 && t.delay <= 0.0 {
                    continue;
                }
                for prop in ANIMATABLE {
                    if t.property != "all" && t.property != *prop {
                        continue;
                    }
                    if property_differs(prop, old, new) {
                        state.transitions.retain(|x| x.prop != *prop);
                        let mut from = before.clone();
                        let mut auto_target = None;
                        if *prop == "height" {
                            use rendrix_css::{BoxSizing, Dim};
                            if let Some(b) = self.layout_result.boxes.get(&(id as u64)) {
                                let edges = b.border[0] + b.padding[0] + b.padding[2] + b.border[2];
                                if before.height == Dim::Auto {
                                    let inset = if before.box_sizing == BoxSizing::ContentBox { edges } else { 0.0 };
                                    Arc::make_mut(&mut from).height = Dim::Px((b.height - inset).max(0.0));
                                }
                                if new.height == Dim::Auto {
                                    // Content extent starts at the border edge and excludes bottom padding.
                                    let content = (b.content_height - b.border[0] - b.padding[0]).max(0.0);
                                    auto_target = Some(content + if new.box_sizing == BoxSizing::BorderBox { edges } else { 0.0 });
                                }
                            }
                        }
                        state.transitions.push(ActiveTransition { prop, from, auto_target, start: now, duration: t.duration, delay: t.delay, timing: t.timing.clone() });
                    }
                }
            }
        }
        // Keyframe animations: start new names, drop removed ones.
        state.animations.retain(|a| new.animations.iter().any(|s| s.name == a.name));
        for (i, spec) in new.animations.iter().enumerate() {
            if !state.animations.iter().any(|a| a.name == spec.name) && has_keyframes[i] {
                state.animations.push(ActiveAnimation { name: spec.name.clone(), spec_index: i, finished: false, start: now });
            }
        }
        for a in state.animations.iter_mut() {
            if let Some(i) = new.animations.iter().position(|s| s.name == a.name) {
                a.spec_index = i;
            }
        }
        if state.transitions.is_empty() && state.animations.is_empty() {
            self.anim.remove(&id);
        }
    }

    /// The style as displayed at time `now` (base style plus transitions and animations).
    pub(crate) fn effective_from(&self, id: NodeId, base: &Arc<ComputedStyle>, now: f64) -> Arc<ComputedStyle> {
        let Some(state) = self.anim.get(&id) else { return base.clone() };
        let parent_style = self.doc.parent(id).and_then(|p| self.styles.get(p as usize).cloned().flatten());
        let default_parent = ComputedStyle::default();
        let sc = self.motion_context(id);
        // Animated custom properties (`@keyframes { to { --angle: 360deg } }`) re-cascade the
        // element with the sampled values, so every property using `var(--angle)` follows.
        let mut overrides: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        for a in &state.animations {
            let (Some(kf), Some(spec)) = (self.rules.keyframes.get(&a.name), base.animations.get(a.spec_index)) else { continue };
            let Some((spec, elapsed)) = self.animation_time(id, base, spec, a.spec_index, (now - a.start) as f32) else { continue };
            if let Some(m) = rendrix_css::animation::sample_custom_properties(base, kf, &spec, elapsed, &self.rules.properties, &sc) {
                overrides.extend(m);
            }
        }
        let recomputed;
        let base: &Arc<ComputedStyle> = if overrides.is_empty() || self.doc.element(id).is_none() {
            base
        } else {
            let mut sc2 = sc.clone();
            sc2.custom_overrides = Some(Arc::new(overrides));
            let inline = self.doc.element(id).unwrap().inline_style.clone();
            recomputed = Arc::new(compute_style(&ElRef::new(&self.doc, id), &self.rules, &inline, parent_style.as_deref(), &sc2, None));
            &recomputed
        };
        let animations = state.animations.iter().filter_map(|a| {
            let (kf, spec) = (self.rules.keyframes.get(&a.name)?, base.animations.get(a.spec_index)?);
            let (spec, elapsed) = self.animation_time(id, base, spec, a.spec_index, (now - a.start) as f32)?;
            Some((&**kf, spec, elapsed))
        });
        Arc::new(sample_motion(base, parent_style.as_deref().unwrap_or(&default_parent), &sc, &state.transitions, animations, now))
    }

    /// What values in an element's keyframes are computed against.
    pub(crate) fn motion_context(&self, id: NodeId) -> StyleContext {
        let sc = self.style_context();
        if sc.container_sizes.is_empty() {
            return sc;
        }
        with_container_basis(&ElRef::new(&self.doc, id), &sc, false)
    }

    /// Return nodes needing their final sample and whether it can change geometry.
    pub(crate) fn tick_motion(&mut self, now: f64) -> (Vec<NodeId>, bool) {
        let mut ended = Vec::new();
        let mut layout = false;
        let mut done_nodes = Vec::new();
        for (id, st) in self.anim.iter_mut() {
            let mut changed = false;
            st.transitions.retain(|t| {
                let running = (now - t.start) as f32 - t.delay < t.duration;
                if !running {
                    changed = true;
                    layout |= ComputedStyle::is_layout_prop(t.prop);
                }
                running
            });
            let base = self.styles.get(*id as usize).cloned().flatten();
            st.animations.retain_mut(|a| {
                let Some(spec) = base.as_ref().and_then(|b| b.animations.get(a.spec_index)) else { return false };
                // Scroll-driven animations live as long as their declaration does.
                if base.as_ref().is_some_and(|b| Engine::scroll_driven(b, a.spec_index)) {
                    return true;
                }
                let finished = !spec.iterations.is_infinite() && spec.duration > 0.0 && (now - a.start) as f32 - spec.delay >= spec.duration * spec.iterations;
                if finished && !a.finished {
                    changed = true;
                    layout |= self.rules.keyframes.get(&a.name).is_some_and(|kf| {
                        kf.frames.iter().flat_map(|(_, ds)| ds).any(|d| {
                            d.name.starts_with("--") || ComputedStyle::decl_affects_layout(&d.name)
                        })
                    });
                }
                a.finished = finished;
                !finished || matches!(spec.fill, rendrix_css::FillMode::Forwards | rendrix_css::FillMode::Both)
            });
            if changed {
                ended.push(*id);
            }
            if st.transitions.is_empty() && st.animations.is_empty() {
                done_nodes.push(*id);
            }
        }
        for id in done_nodes {
            self.anim.remove(&id);
        }
        (ended, layout)
    }

    /// Whether any transition or animation still changes something. One that only holds its last
    /// keyframe (`animation-fill-mode: forwards`) does not, so the page can rest.
    pub(crate) fn motion_running(&self) -> bool {
        self.anim.iter().any(|(id, st)| {
            let base = self.styles.get(*id as usize).and_then(|s| s.as_ref());
            !st.transitions.is_empty()
                || st.animations.iter().any(|a| {
                    let spec = base.and_then(|b| b.animations.get(a.spec_index));
                    !a.finished && !spec.is_some_and(|s| s.duration <= 0.0 && self.now - a.start > s.delay as f64)
                })
        })
    }

    /// True when any currently-running transition or keyframe animation can
    /// change box geometry. Paint-only motion (opacity, colours, transforms, …)
    /// returns false so frames repaint without a Taffy re-solve.
    pub(crate) fn anim_needs_layout(&self) -> bool {
        for (id, st) in &self.anim {
            for t in &st.transitions {
                if ComputedStyle::is_layout_prop(t.prop) {
                    // `all` is conservative: check whether the endpoints actually
                    // differ in a layout-affecting property.
                    if t.prop != "all" {
                        return true;
                    }
                    if let Some(base) = self.styles.get(*id as usize).and_then(|s| s.as_ref()) {
                        if !t.from.layout_eq(base) {
                            return true;
                        }
                    } else {
                        return true;
                    }
                }
            }
            for a in &st.animations {
                // Only running animations force per-frame layout; retained
                // fill-forwards finales are static (their geometry is already built).
                let running = self
                    .styles
                    .get(*id as usize)
                    .and_then(|s| s.as_ref())
                    .and_then(|b| b.animations.get(a.spec_index))
                    .is_some_and(|s| {
                        s.iterations.is_infinite()
                            || (self.now - a.start) as f32 - s.delay < s.duration * s.iterations
                    });
                if !running {
                    continue;
                }
                let Some(kf) = self.rules.keyframes.get(&a.name) else { continue };
                // Inspect the keyframe declarations: any layout-affecting name forces layout.
                if kf
                    .frames
                    .iter()
                    .flat_map(|(_, decls)| decls.iter())
                    // A custom property can feed any property, so it counts as layout.
                    .any(|d| d.name.starts_with("--") || ComputedStyle::decl_affects_layout(&d.name))
                {
                    return true;
                }
            }
        }
        false
    }

    /// Ids with running paint-only motion (transitions/animations that do not
    /// affect layout). Their boxes must be rebuilt each frame for fresh
    /// effective styles, but Taffy can be skipped.
    pub(crate) fn anim_paint_ids(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        for (id, st) in &self.anim {
            if st.transitions.is_empty() && st.animations.is_empty() {
                continue;
            }
            // Skip layout-affecting motion here; the full layout path covers it.
            // (Check per-node to avoid one width transition forcing all nodes paint-only.)
            let mut needs_layout = false;
            for t in &st.transitions {
                if ComputedStyle::is_layout_prop(t.prop) {
                    if t.prop != "all" {
                        needs_layout = true;
                        break;
                    }
                    if let Some(base) = self.styles.get(*id as usize).and_then(|s| s.as_ref()) {
                        if !t.from.layout_eq(base) {
                            needs_layout = true;
                            break;
                        }
                    } else {
                        needs_layout = true;
                        break;
                    }
                }
            }
            if !needs_layout {
                for a in &st.animations {
                    let running = self
                        .styles
                        .get(*id as usize)
                        .and_then(|s| s.as_ref())
                        .and_then(|b| b.animations.get(a.spec_index))
                        .is_some_and(|s| {
                            s.iterations.is_infinite()
                                || (self.now - a.start) as f32 - s.delay < s.duration * s.iterations
                        });
                    if !running {
                        continue;
                    }
                    if let Some(kf) = self.rules.keyframes.get(&a.name) {
                        if kf.frames.iter().flat_map(|(_, d)| d.iter()).any(|d| ComputedStyle::decl_affects_layout(&d.name)) {
                            needs_layout = true;
                            break;
                        }
                    }
                }
            }
            if !needs_layout {
                out.push(*id);
            }
        }
        out
    }

    /// Every id with any transition or animation state, running or retained (fill-forwards).
    /// Their effective styles are sampled per frame, so the incremental box patcher must
    /// rebuild their units even when the DOM itself did not change.
    pub(crate) fn anim_ids(&self) -> Vec<NodeId> {
        self.anim.keys().copied().collect()
    }

    /// Effective style of an element at the engine's current time.
    pub fn style_of(&self, id: NodeId) -> Option<Arc<ComputedStyle>> {
        let base = self.styles.get(id as usize)?.as_ref()?;
        if self.anim.contains_key(&id) {
            Some(self.effective_from(id, base, self.now))
        } else {
            Some(base.clone())
        }
    }

    pub fn pseudo_style_of(&self, id: NodeId, before: bool) -> Option<Arc<ComputedStyle>> {
        self.pseudo.get(&(id, before)).cloned()
    }

    pub(crate) fn doc_capacity(&self) -> usize {
        self.doc.capacity()
    }
}

/// `base` as displayed at `now`: transitions first, then each keyframe animation over the result.
/// Animations come with the time elapsed since they started.
pub(crate) fn sample_motion<'a>(
    base: &ComputedStyle,
    parent: &ComputedStyle,
    sc: &StyleContext,
    transitions: &[ActiveTransition],
    animations: impl Iterator<Item = (&'a rendrix_css::parser::Keyframes, std::borrow::Cow<'a, rendrix_css::AnimationSpec>, f32)>,
    now: f64,
) -> ComputedStyle {
    let mut out = base.clone();
    for t in transitions {
        let elapsed = (now - t.start) as f32 - t.delay;
        let p = if elapsed < 0.0 { 0.0 } else if t.duration <= 0.0 { 1.0 } else { (elapsed / t.duration).min(1.0) };
        if p < 1.0 {
            let progress = if elapsed < 0.0 { 0.0 } else { t.timing.eval(p) };
            if let Some(height) = t.auto_target {
                out.height = rendrix_css::animation::lerp_dim(t.from.height, rendrix_css::Dim::Px(height), progress);
            } else {
                interpolate_property(t.prop, &t.from, base, progress, &mut out);
            }
        }
    }
    for (kf, spec, elapsed) in animations {
        if let Some(sample) = sample_animation(&out, parent, kf, &spec, elapsed, sc) {
            out = sample.style;
        }
    }
    out
}

fn extract_url(src: &str) -> Option<String> {
    let start = src.find("url(")? + 4;
    let rest = &src[start..];
    let end = rest.find(')')?;
    Some(rest[..end].trim().trim_matches(|c| c == '"' || c == '\'').to_string())
}

/// Collapse `.` and `..` segments of a bundle-relative asset path (`ui/themes/../fonts/a.woff`
/// → `ui/fonts/a.woff`). Leading `..` that would escape the bundle root are dropped.
pub(crate) fn normalize_asset_path(path: &str) -> String {
    if path.contains("://") || path.starts_with("data:") {
        return path.to_string();
    }
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// Rewrite every relative `url(...)` in a declaration value to a bundle-root key resolved
/// against the directory of the stylesheet that declared it.
pub(crate) fn rebase_urls(value: &str, base: &str) -> String {
    let mut out = String::with_capacity(value.len() + 16);
    let mut rest = value;
    loop {
        let Some(i) = rest.to_ascii_lowercase().find("url(") else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..i + 4]);
        let after = &rest[i + 4..];
        let Some(close) = after.find(')') else {
            out.push_str(after);
            break;
        };
        let raw = after[..close].trim();
        let unq = raw.trim_matches(|c| c == '"' || c == '\'');
        let absolute = unq.is_empty() || unq.contains("://") || unq.starts_with("data:") || unq.starts_with('/') || unq.starts_with('#');
        if absolute {
            out.push_str(&after[..close]);
        } else {
            out.push('"');
            out.push_str(&normalize_asset_path(&format!("{}/{}", base.trim_end_matches('/'), unq)));
            out.push('"');
        }
        rest = &after[close..];
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{Engine, MapAssets};
    use rendrix_dom::Document;

    fn engine(html: &str, css: &str, w: f32, h: f32) -> Engine {
        let src = format!("<html><head><style>{css}</style></head><body>{html}</body></html>");
        let mut e = Engine::with_document(Document::parse(&src), Box::new(MapAssets::default()));
        e.set_viewport(w, h, 1.0);
        e.update(0.0);
        e
    }

    fn width_of(e: &Engine, id: &str) -> String {
        let n = e.doc.get_element_by_id(id).unwrap();
        e.computed_value(n, "width")
    }

    #[test]
    fn resize_reuses_ruleset_and_skips_restyle_without_viewport_deps() {
        // P2+P3: static sheets parse once; a resize then rebuilds the same RuleSet and,
        // with no @media and no viewport-relative values, skips the restyle entirely.
        let mut e = engine(r#"<div id="a"><span>x</span></div>"#, "body{margin:0} #a{width:100px} #a span{color:red}", 800.0, 600.0);
        assert!(!e.rules.has_media_rules && !e.rules.uses_viewport_units);
        let (len, full_before, w_before) = (e.rules.len(), e.stats.full_restyles, width_of(&e, "a"));
        assert!(len > 0);
        e.set_viewport(700.0, 600.0, 1.0);
        e.update(0.1);
        assert_eq!(e.stats.full_restyles, full_before, "P3 skips the resize restyle");
        assert_eq!(e.rules.len(), len, "P2 rebuilds the identical RuleSet without reparsing");
        assert_eq!(width_of(&e, "a"), w_before);
    }

    #[test]
    fn a_finished_animation_that_holds_its_end_lets_the_page_rest() {
        let mut e = engine(r#"<div id="a"></div>"#, "@keyframes f{from{opacity:0}to{opacity:.5}} #a{height:10px;animation:f 1s linear forwards}", 100.0, 100.0);
        assert!(e.update(0.5).animating);
        assert!(e.update(1.2).repainted, "the final state is painted");
        let info = e.update(1.3);
        assert!(!info.animating && !info.repainted && !e.needs_update());
        let a = e.doc.get_element_by_id("a").unwrap();
        assert_eq!(e.computed_value(a, "opacity"), "0.5");
    }

    #[test]
    fn a_presenter_moves_a_frame_to_what_a_repaint_shows() {
        let css = "@keyframes m{from{transform:translateX(0) rotate(0deg);opacity:1}to{transform:translateX(100px) rotate(90deg);opacity:.2}}
                   body{margin:0} div{width:20px;height:20px;background:red} #a{animation:m 2s ease infinite} #b{animation:m 3s linear .1s alternate infinite;margin-left:2em}";
        let mut e = engine(r#"<div id="a"></div><div id="b">x</div>"#, css, 400.0, 300.0);
        e.record_motion = true;
        e.force_repaint = true;
        e.update(0.3);
        let mut moved = (*e.display_snapshot()).clone();
        let motions = e.take_motions();
        assert_eq!(motions.len(), 2);
        assert!(motions.iter().all(|m| m.ends().is_infinite()));
        // A text item also carries its element's style. The opacity and transform in there are not
        // drawn (the layer and transform items around it are), so only its key and place count.
        let drawn = |items: &[rendrix_gfx::Item]| -> Vec<String> {
            items.iter().map(|i| match i {
                rendrix_gfx::Item::Text(t) => format!("text {} at {} {} {}", t.content.key(), t.x, t.y, t.width),
                i => format!("{i:?}"),
            }).collect()
        };
        for t in [0.31, 0.9, 1.7, 2.6] {
            motions.iter().for_each(|m| m.apply(&mut moved.items, t));
            e.update(t);
            assert_eq!(drawn(&moved.items), drawn(&e.display_list().items), "at {t}");
        }
    }

    #[test]
    fn motion_that_needs_the_page_is_left_to_it() {
        let css = "@keyframes w{to{width:90px}} @keyframes v{to{--x:1}} @keyframes o{to{opacity:0}}
                   div{width:20px;height:20px} #a{animation:w 2s infinite} #b{animation:v 2s infinite,o 2s infinite} #c{animation:o 2s infinite;animation-timeline:scroll()}";
        let mut e = engine(r#"<div id="a"></div><div id="b"></div><div id="c"></div>"#, css, 400.0, 300.0);
        e.record_motion = true;
        e.update(0.3);
        assert!(e.take_motions().is_empty());
    }

    #[test]
    fn media_queries_and_viewport_units_still_restyle_on_resize() {
        let mut e = engine(r#"<div id="a"></div>"#, "#a{width:100px} @media (max-width: 500px){#a{width:50px}}", 800.0, 600.0);
        assert!(e.rules.has_media_rules);
        let full_before = e.stats.full_restyles;
        e.set_viewport(400.0, 600.0, 1.0);
        e.update(0.1);
        assert!(e.stats.full_restyles > full_before, "breakpoint flip must restyle");
        assert_eq!(width_of(&e, "a"), "50px");

        let mut v = engine(r#"<div id="a"></div>"#, "#a{width:50vw}", 800.0, 600.0);
        assert!(v.rules.uses_viewport_units);
        let full_before = v.stats.full_restyles;
        v.set_viewport(400.0, 600.0, 1.0);
        v.update(0.1);
        assert!(v.stats.full_restyles > full_before, "viewport units must restyle");
        assert_eq!(width_of(&v, "a"), "200px");
    }

    #[test]
    fn inline_viewport_style_forces_restyle_on_resize() {
        let mut e = engine(r#"<div id="a"></div>"#, "#a{width:100px}", 800.0, 600.0);
        assert!(!e.doc.inline_viewport_units);
        let a = e.doc.get_element_by_id("a").unwrap();
        e.doc.set_attr(a, "style", "width: 10vw");
        e.update(0.1);
        assert!(e.doc.inline_viewport_units);
        let full_before = e.stats.full_restyles;
        e.set_viewport(400.0, 600.0, 1.0);
        e.update(0.2);
        assert!(e.stats.full_restyles > full_before);
        assert_eq!(width_of(&e, "a"), "40px");
    }
}
