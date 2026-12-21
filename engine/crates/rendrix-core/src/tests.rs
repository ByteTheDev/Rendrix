use super::*;
use rendrix_css::Cursor;
use rendrix_dom::Document;

fn engine(html: &str, css: &str, w: f32, h: f32) -> Engine {
    let src = format!("<html><head><style>{css}</style></head><body>{html}</body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(MapAssets::default()));
    e.set_viewport(w, h, 1.0);
    e.update(0.0);
    e
}

fn by_id(e: &Engine, id: &str) -> NodeId {
    e.doc.get_element_by_id(id).unwrap_or_else(|| panic!("no #{id}"))
}

fn rect(e: &Engine, id: &str) -> [f32; 4] {
    e.element_rect(by_id(e, id)).unwrap_or_else(|| panic!("no rect for #{id}"))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

#[test]
fn flexbox_layout_from_css() {
    let e = engine(
        r#"<div id="row"><div id="a"></div><div id="b"></div><div id="c"></div></div>"#,
        "body{margin:0} #row{display:flex;width:400px;height:100px;gap:10px;padding:10px} #a{width:80px} #b{flex:1} #c{width:60px;height:30px}",
        800.0,
        600.0,
    );
    let (a, b, c) = (rect(&e, "a"), rect(&e, "b"), rect(&e, "c"));
    assert!(near(a[0], 10.0) && near(a[2], 80.0), "{a:?}");
    assert!(near(b[0], 100.0), "second item after 80 + gap: {b:?}");
    assert!(near(b[2], 400.0 - 80.0 - 60.0 - 20.0), "flex:1 takes the rest of the 400px content box: {b:?}");
    assert!(near(c[0] + c[2], 410.0), "last item ends at the content edge: {c:?}");
    assert!(near(a[3], 100.0), "stretched to the container content height: {a:?}");
    assert!(near(c[3], 30.0));
}

#[test]
fn block_text_wraps_and_sizes_to_content() {
    let e = engine(r#"<p id="p">The quick brown fox jumps over the lazy dog again and again</p>"#, "body{margin:0} p{margin:0;width:120px;font-size:16px}", 800.0, 600.0);
    let p = rect(&e, "p");
    assert!(near(p[2], 120.0));
    assert!(p[3] > 40.0, "wrapped onto several lines: {p:?}");
    let e2 = engine(r#"<p id="p">short</p>"#, "body{margin:0} p{margin:0;font-size:16px}", 800.0, 600.0);
    assert!(rect(&e2, "p")[3] < 24.0, "one line high");
}


/// The float/clear re-arrange pass and Taffy's `calc()` probe are whole-tree walks that are
/// skipped when no live style needs them. The counters that gate them must track styles as
/// they are written, replaced and retired, or a float would silently stop being laid out.
#[test]
fn float_and_calc_style_counters_gate_the_post_passes() {
    let mut e = engine(
        r#"<div id="box"><div id="fl" class="f">float</div><p id="txt">body text that flows beside the float</p></div>"#,
        "body{margin:0} #box{width:300px} .f{float:left;width:80px;height:40px} p{margin:0}",
        800.0,
        600.0,
    );
    assert!(e.has_float_or_clear(), "a floating box keeps the post-pass enabled");
    assert!(!e.has_calc_styles(), "no calc() in this document");
    let before = rect(&e, "txt");

    // Dropping the float must retire its counter, or the gate would stay on forever.
    let fl = by_id(&e, "fl");
    e.doc.set_attr(fl, "class", "");
    e.update(1.0);
    assert!(!e.has_float_or_clear(), "removing the last float retires the counter");
    let after = rect(&e, "txt");
    // Floating, the div sits beside the paragraph (both at the top); in flow it pushes the paragraph
    // down by its own line height, so the move proves the post-pass stopped re-arranging.
    assert!(near(before[1], 0.0), "paragraph starts at the top beside the float: {before:?}");
    assert!(after[1] > before[1], "without the float the div takes flow space above the paragraph: {before:?} -> {after:?}");

    // Re-adding it re-arms the pass and the float is placed again.
    e.doc.set_attr(fl, "class", "f");
    e.update(2.0);
    assert!(e.has_float_or_clear(), "float re-armed");
    assert!(near(rect(&e, "txt")[1], before[1]), "float wrap restored");

    // A generated box's float counts too: ::before content is a real box in the tree.
    let g = engine(r#"<div id="box"><p id="txt">text</p></div>"#, "body{margin:0} #box{width:300px} p::before{content:'*';float:left;width:20px;height:20px}", 800.0, 600.0);
    // The generated box is a real float in the box tree, so it must arm the same counter; float
    // geometry itself is covered by `text_wraps_around_a_float` and the stacked-float test.
    assert!(g.has_float_or_clear(), "a ::before float keeps the post-pass enabled");
    assert!(rect(&g, "txt")[2] > 0.0);

    // calc() dimensions are counted as well.
    let mut c = engine(
        r#"<div id="a"></div>"#,
        "body{margin:0} #a{width:calc(50% - 10px);height:20px}",
        800.0,
        600.0,
    );
    assert!(c.has_calc_styles(), "the calc() width is counted");
    assert!(near(rect(&c, "a")[2], 390.0), "calc() resolved against the parent: {:?}", rect(&c, "a"));
    let a = by_id(&c, "a");
    c.doc.set_attr(a, "style", "width:120px;height:20px");
    c.update(1.0);
    assert!(!c.has_calc_styles(), "removing the calc() width retires the counter");
    assert!(near(rect(&c, "a")[2], 120.0));
}

/// A float added *after* a frame with none must re-enable the post-pass that was skipped, or the
/// float would be laid out but never re-arranged.
#[test]
fn float_added_later_still_re_arranges() {
    let mut e = engine(r#"<div id="box"><p id="txt">text beside nothing yet</p></div>"#, "body{margin:0} #box{width:300px} p{margin:0} .f{float:left;width:100px}", 800.0, 600.0);
    assert!(!e.has_float_or_clear());
    let y0 = rect(&e, "txt")[1];
    let p = by_id(&e, "txt");
    e.doc.set_attr(p, "class", "f");
    e.update(1.0);
    assert!(e.has_float_or_clear(), "the new float is counted");
    assert!(near(rect(&e, "txt")[0], 0.0) && near(rect(&e, "txt")[1], y0), "the float is placed by the post-pass");
}

#[test]
fn inline_elements_flow_inside_one_paragraph() {
    let e = engine(r#"<p id="p">Hello <b id="b">bold</b> and <i>italic</i> text</p>"#, "body{margin:0} p{margin:0}", 800.0, 600.0);
    let p = rect(&e, "p");
    assert!(p[3] < 24.0, "single line: {p:?}");
    let b = rect(&e, "b");
    assert!(b[2] > 15.0 && b[2] < 60.0 && b[0] > 20.0, "inline <b> has a box inside the line: {b:?}");
    assert!(e.display_list().items.iter().filter(|i| matches!(i, rendrix_gfx::Item::Text(_))).count() == 1, "one text item for the whole paragraph");
}

#[test]
fn margin_padding_border_and_box_sizing() {
    let e = engine(
        r#"<div id="a"></div><div id="b"></div>"#,
        "body{margin:0} #a{width:100px;height:50px;padding:10px;border:5px solid red;margin:20px} #b{box-sizing:border-box;width:100px;height:50px;padding:10px;border:5px solid red}",
        800.0,
        600.0,
    );
    let (a, b) = (rect(&e, "a"), rect(&e, "b"));
    assert!(near(a[0], 20.0) && near(a[1], 20.0) && near(a[2], 130.0) && near(a[3], 80.0), "{a:?}");
    assert!(near(b[2], 100.0) && near(b[3], 50.0), "{b:?}");
    assert!(near(b[1], 20.0 + 80.0 + 20.0), "after a's bottom margin: {b:?}");
}

#[test]
fn cascade_specificity_inheritance_and_variables() {
    let e = engine(
        r#"<div id="p" class="x"><span id="s">t</span></div>"#,
        ":root{--w:70px} .x{color:rgb(10,20,30)} div#p{--h:20px} #s{display:block;width:var(--w);height:var(--h)}",
        800.0,
        600.0,
    );
    let s = by_id(&e, "s");
    assert_eq!(e.computed_value(s, "color"), "rgb(10, 20, 30)", "inherited");
    assert_eq!(e.computed_value(s, "width"), "70px");
    assert_eq!(e.computed_value(s, "height"), "20px");
}

#[test]
fn media_queries_follow_the_viewport() {
    let mut e = engine(r#"<div id="a"></div>"#, "body{margin:0} #a{height:10px;width:100px} @media (max-width: 500px){#a{width:50px}}", 800.0, 600.0);
    assert!(near(rect(&e, "a")[2], 100.0));
    e.set_viewport(400.0, 600.0, 1.0);
    e.update(0.1);
    assert!(near(rect(&e, "a")[2], 50.0));
}

#[test]
fn dom_mutation_updates_layout() {
    let mut e = engine(r#"<div id="box"></div>"#, "body{margin:0} #box{width:100px;height:40px;background:#123}", 800.0, 600.0);
    assert!(near(rect(&e, "box")[3], 40.0));
    let b = by_id(&e, "box");
    e.doc.set_attr(b, "style", "height: 90px");
    e.update(0.1);
    assert!(near(rect(&e, "box")[3], 90.0));
    let child = e.doc.create_element("div");
    e.doc.set_attr(child, "style", "height:25px;width:10px");
    e.doc.append_child(b, child).unwrap();
    e.update(0.2);
    assert!(near(rect(&e, "box")[3], 90.0), "explicit height unaffected by child");
    e.doc.remove(b);
    e.update(0.3);
    assert!(e.element_rect(b).is_none(), "removed element has no geometry");
}

#[test]
fn hover_state_restyles_and_incremental_restyle_is_scoped() {
    let mut e = engine(r#"<div id="a" class="btn"></div><div id="b" class="btn"></div>"#, ".btn{width:50px;height:20px;background:rgb(0,0,255)} .btn:hover{background:rgb(255,0,0)}", 800.0, 600.0);
    let a = by_id(&e, "a");
    let full_before = e.stats.full_restyles;
    assert_eq!(e.computed_value(a, "background-color"), "rgb(0, 0, 255)");
    e.doc.set_hover_chain(Some(a));
    let info = e.update(0.1);
    assert!(info.repainted);
    assert_eq!(e.computed_value(a, "background-color"), "rgb(255, 0, 0)");
    assert_eq!(e.computed_value(by_id(&e, "b"), "background-color"), "rgb(0, 0, 255)");
    assert_eq!(e.stats.full_restyles, full_before, "hover change did not restyle the whole document");
    e.doc.set_hover_chain(None);
    e.update(0.2);
    assert_eq!(e.computed_value(a, "background-color"), "rgb(0, 0, 255)");
}

#[test]
fn a_script_set_value_repaints_the_control() {
    let mut e = engine(r#"<div><input id="a" type="text"></div><textarea id="b"></textarea>"#, "", 400.0, 200.0);
    let texts = |e: &Engine| -> Vec<String> {
        e.display_list().items.iter().filter_map(|i| if let rendrix_gfx::Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.as_str()).collect::<String>()) } else { None }).filter(|t| !t.is_empty()).collect()
    };
    assert!(texts(&e).is_empty(), "{:?}", texts(&e));
    let (a, b) = (by_id(&e, "a"), by_id(&e, "b"));
    e.doc.set_form_value(a, "Ada");
    e.update(16.0);
    assert_eq!(texts(&e), ["Ada"]);
    e.doc.set_form_value(b, "notes");
    e.update(32.0);
    assert_eq!(texts(&e), ["Ada", "notes"]);
}

#[test]
fn idle_frames_do_no_work() {
    let mut e = engine("<p>hi</p>", "", 300.0, 200.0);
    let frames = e.stats.frames;
    let info = e.update(1.0);
    assert!(!info.repainted && !info.animating);
    assert_eq!(e.stats.frames, frames);
}

#[test]
fn hit_testing_respects_z_order_clip_and_pointer_events() {
    let e = engine(
        r#"<div id="back"></div><div id="front"></div><div id="clipper"><div id="inner"></div></div><div id="ghost"></div>"#,
        "body{margin:0} div{position:absolute;width:100px;height:100px} #back{left:0;top:0;z-index:1} #front{left:50px;top:50px;z-index:2}
         #clipper{left:300px;top:0;width:50px;height:50px;overflow:hidden} #inner{left:0;top:0;width:200px;height:200px}
         #ghost{left:0;top:0;z-index:9;pointer-events:none}",
        800.0,
        600.0,
    );
    assert_eq!(e.hit_test(10.0, 10.0), Some(by_id(&e, "back")), "ghost ignores pointer events");
    assert_eq!(e.hit_test(75.0, 75.0), Some(by_id(&e, "front")), "higher z-index wins in the overlap");
    assert_eq!(e.hit_test(320.0, 20.0), Some(by_id(&e, "inner")));
    assert_eq!(e.hit_test(320.0, 120.0), None, "outside the overflow:hidden clip");
    assert_eq!(e.hit_test(700.0, 500.0), None);
}

#[test]
fn transforms_move_hit_regions() {
    let e = engine(r#"<div id="t"></div>"#, "body{margin:0} #t{width:100px;height:100px;transform:translate(200px, 0) scale(0.5)}", 800.0, 600.0);
    let t = by_id(&e, "t");
    assert_eq!(e.hit_test(250.0, 50.0), Some(t), "scaled about its centre: occupies x 225..275");
    assert_ne!(e.hit_test(50.0, 50.0), Some(t), "the element is no longer at its original position");
    assert_ne!(e.hit_test(205.0, 5.0), Some(t), "outside the scaled box");
    let r = e.element_rect(t).unwrap();
    assert!(near(r[0], 225.0) && near(r[2], 50.0), "{r:?}");
}

#[test]
fn cursor_comes_from_style_and_element_kind() {
    let e = engine(r##"<div id="p" style="cursor:pointer;width:50px;height:50px"></div><input id="i" style="position:absolute;left:100px;top:0"><a id="a" href="#x" style="position:absolute;left:300px;top:0">link</a>"##, "body{margin:0}", 800.0, 600.0);
    assert_eq!(e.cursor_at(10.0, 10.0), Cursor::Pointer);
    assert_eq!(e.cursor_at(110.0, 8.0), Cursor::Text);
    assert_eq!(e.cursor_at(305.0, 8.0), Cursor::Pointer);
    assert_eq!(e.cursor_at(700.0, 500.0), Cursor::Default);
}

#[test]
fn scrolling_moves_content_and_hit_regions() {
    let mut e = engine(r#"<div id="s"><div id="tall"></div></div>"#, "body{margin:0} #s{width:200px;height:100px;overflow:auto} #tall{height:500px;background:#abc}", 800.0, 600.0);
    let s = by_id(&e, "s");
    let (sw, sh, cw, ch) = e.scroll_metrics(s).unwrap();
    assert!(near(sh, 500.0) && near(ch, 100.0) && near(sw, 200.0) && near(cw, 200.0), "{sw} {sh} {cw} {ch}");
    assert!(e.scroll_by(50.0, 50.0, 0.0, 120.0));
    e.update(0.1);
    assert_eq!(e.get_scroll(s), (0.0, 120.0));
    assert!(near(rect(&e, "tall")[1], -120.0));
    assert!(e.scroll_by(50.0, 50.0, 0.0, 10_000.0));
    e.update(0.2);
    assert_eq!(e.get_scroll(s).1, 400.0, "clamped to scrollHeight - clientHeight");
    assert!(!e.scroll_by(50.0, 50.0, 0.0, 10.0), "already at the end");
}

#[test]
fn document_scrolls_when_content_is_taller_than_the_viewport() {
    let mut e = engine(r#"<div id="tall" style="height:2000px"></div>"#, "body{margin:0}", 400.0, 300.0);
    assert!(e.scroll_by(10.0, 10.0, 0.0, 500.0));
    e.update(0.1);
    assert!(near(rect(&e, "tall")[1], -500.0));
}

#[test]
fn transitions_interpolate_and_finish() {
    let mut e = engine(r#"<div id="a" class="c"></div>"#, "body{margin:0} #a{width:100px;height:10px;opacity:1;transition:opacity 1s linear} #a.faded{opacity:0}", 800.0, 600.0);
    let a = by_id(&e, "a");
    e.update(1.0);
    e.doc.toggle_class(a, "faded", Some(true));
    e.update(1.0);
    let at0: f32 = e.computed_value(a, "opacity").parse().unwrap();
    assert!(at0 > 0.95, "starts at the old value: {at0}");
    let info = e.update(1.5);
    assert!(info.animating);
    let mid: f32 = e.computed_value(a, "opacity").parse().unwrap();
    assert!((mid - 0.5).abs() < 0.05, "halfway: {mid}");
    let info = e.update(2.5);
    let end: f32 = e.computed_value(a, "opacity").parse().unwrap();
    assert_eq!(end, 0.0);
    assert!(!info.animating, "no more frames needed after the transition");
}

#[test]
fn keyframe_animation_runs_and_loops() {
    let mut e = engine(r#"<div id="a"></div>"#, "@keyframes grow{from{width:0px}to{width:100px}} body{margin:0} #a{height:10px;animation:grow 2s linear infinite}", 800.0, 600.0);
    let a = by_id(&e, "a");
    e.update(10.0);
    e.update(11.0);
    let w: f32 = e.computed_value(a, "width").trim_end_matches("px").parse().unwrap();
    assert!((w - 50.0).abs() < 2.0, "halfway through the first cycle: {w}");
    let info = e.update(13.0);
    let w: f32 = e.computed_value(a, "width").trim_end_matches("px").parse().unwrap();
    assert!((w - 50.0).abs() < 2.0, "second cycle: {w}");
    assert!(info.animating);
}

#[test]
fn text_input_editing_operations() {
    let mut e = engine(r#"<input id="i" value="hello world">"#, "body{margin:0}", 800.0, 600.0);
    let i = by_id(&e, "i");
    e.doc.set_focus(Some(i));
    e.doc.set_selection(i, 5, 5);
    let r = e.edit(i, EditOp::Insert(",".into()));
    assert!(r.value_changed);
    assert_eq!(e.doc.value(i), "hello, world");
    e.edit(i, EditOp::Backspace { word: false });
    e.edit(i, EditOp::Backspace { word: false });
    assert_eq!(e.doc.value(i), "hell world");
    e.edit(i, EditOp::Home { shift: false });
    e.edit(i, EditOp::Right { shift: true, word: true });
    e.edit(i, EditOp::Insert("X".into()));
    assert_eq!(e.doc.value(i), "Xworld");
    e.edit(i, EditOp::SelectAll);
    e.edit(i, EditOp::Insert("a\nb".into()));
    assert_eq!(e.doc.value(i), "a b", "single-line input flattens newlines");
    e.doc.set_form_value(i, "héllo");
    e.doc.set_selection(i, 5, 5);
    e.edit(i, EditOp::Left { shift: false, word: false });
    e.edit(i, EditOp::Delete { word: false });
    assert_eq!(e.doc.value(i), "hélo", "multi-byte characters stay intact");
    e.doc.set_attr(i, "maxlength", "3");
    e.edit(i, EditOp::SelectAll);
    e.edit(i, EditOp::Insert("abcdef".into()));
    assert_eq!(e.doc.value(i), "abc");
}

#[test]
fn text_input_undo_redo_restores_snapshots() {
    let mut e = engine(r#"<input id="i" value="">"#, "body{margin:0}", 800.0, 600.0);
    let i = by_id(&e, "i");
    e.doc.set_focus(Some(i));
    assert!(!e.edit(i, EditOp::Undo).value_changed, "empty undo stack is a no-op");
    e.edit(i, EditOp::Insert("hello".into()));
    e.edit(i, EditOp::Insert(" world".into()));
    assert_eq!(e.doc.value(i), "hello world");
    assert!(e.edit(i, EditOp::Undo).value_changed);
    assert_eq!(e.doc.value(i), "hello");
    assert!(e.edit(i, EditOp::Undo).value_changed);
    assert_eq!(e.doc.value(i), "");
    assert!(!e.edit(i, EditOp::Undo).value_changed, "stack exhausted");
    assert!(e.edit(i, EditOp::Redo).value_changed);
    assert_eq!(e.doc.value(i), "hello");
    assert!(e.edit(i, EditOp::Redo).value_changed);
    assert_eq!(e.doc.value(i), "hello world");
    assert!(!e.edit(i, EditOp::Redo).value_changed, "redo stack exhausted");
    // A new edit clears the redo stack.
    e.edit(i, EditOp::Undo);
    e.edit(i, EditOp::Insert("!".into()));
    assert_eq!(e.doc.value(i), "hello!");
    assert!(!e.edit(i, EditOp::Redo).value_changed);
}

#[test]
fn textarea_keeps_newlines_and_moves_vertically() {
    let mut e = engine(r#"<textarea id="t" style="width:200px;height:80px"></textarea>"#, "body{margin:0}", 800.0, 600.0);
    let t = by_id(&e, "t");
    e.doc.set_focus(Some(t));
    e.edit(t, EditOp::Insert("one\ntwo\nthree".into()));
    assert_eq!(e.doc.value(t), "one\ntwo\nthree");
    e.update(0.1);
    e.edit(t, EditOp::Up { shift: false });
    let caret = e.doc.element(t).unwrap().form.selection_end;
    assert!((4..=7).contains(&caret), "caret moved onto the second line: {caret}");
    e.edit(t, EditOp::Home { shift: false });
    assert_eq!(e.doc.element(t).unwrap().form.selection_end, 4);
}

#[test]
fn display_list_contains_backgrounds_borders_radius_and_text() {
    use rendrix_gfx::{Fill, Item};
    let e = engine(
        r#"<div id="card">Title</div>"#,
        "body{margin:0;background:#101010} #card{width:200px;height:80px;background:#ff0000;border:2px solid #00ff00;border-radius:12px;color:#fff;box-shadow:0 4px 12px #000}",
        400.0,
        300.0,
    );
    let list = e.display_list();
    assert_eq!(list.background, Color::from_u8(16, 16, 16, 1.0), "body background propagates to the canvas");
    let rects: Vec<_> = list.items.iter().filter_map(|i| if let Item::Rect(r) = i { Some(r) } else { None }).collect();
    assert_eq!(rects.len(), 1, "body background is not painted twice");
    assert!(matches!(rects[0].fill, Fill::Solid(c) if c == Color::from_u8(255, 0, 0, 1.0)));
    assert_eq!(rects[0].radii, [12.0; 4]);
    assert_eq!(rects[0].border.as_ref().unwrap().widths, [2.0; 4]);
    assert!(list.items.iter().any(|i| matches!(i, Item::Shadow(_))));
    assert!(list.items.iter().any(|i| matches!(i, Item::Text(_))));
}

#[test]
fn per_side_border_colors_and_styles_reach_the_display_list() {
    use rendrix_gfx::Item;
    let e = engine(
        r#"<div id="d">x</div>"#,
        "body{margin:0} #d{width:40px;height:20px;border-width:2px 3px 4px 5px;border-style:solid dashed dotted double;border-color:red green blue yellow}",
        400.0,
        300.0,
    );
    let rects: Vec<_> = e
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let Item::Rect(r) = i { Some(r) } else { None })
        .collect();
    let b = rects.iter().find_map(|r| r.border.as_ref()).expect("border in display list");
    assert_eq!(b.widths, [2.0, 3.0, 4.0, 5.0]);
    assert_eq!(b.colors[0], Color::from_u8(255, 0, 0, 1.0));
    assert_eq!(b.colors[1], Color::from_u8(0, 128, 0, 1.0));
    assert_eq!(b.colors[2], Color::from_u8(0, 0, 255, 1.0));
    assert_eq!(b.colors[3], Color::from_u8(255, 255, 0, 1.0));
    assert_eq!(b.styles, [0, 1, 2, 3]);
}

#[test]
fn generated_content_and_lists() {
    let e = engine(r#"<ul><li id="l1">one</li><li>two</li></ul><span id="q" class="q">x</span>"#, "body{margin:0} .q::before{content:'['} .q::after{content:']'}", 400.0, 300.0);
    let texts: Vec<String> = e
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let rendrix_gfx::Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.clone()).collect::<String>()) } else { None })
        .collect();
    // Outside markers (the default) are their own box hanging in the gutter.
    assert!(texts.iter().any(|t| t == "\u{2022} ") && texts.iter().any(|t| t == "one"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "[x]"), "{texts:?}");
}

#[test]
fn buttons_and_atomic_inlines_shrink_wrap_and_flow() {
    let e = engine(r#"<div id="d"><button id="b1">One</button> <button id="b2">Two</button></div>"#, "body{margin:0}", 800.0, 600.0);
    let (b1, b2, d) = (rect(&e, "b1"), rect(&e, "b2"), rect(&e, "d"));
    assert!(b1[2] > 20.0 && b1[2] < 100.0, "button is shrink-to-fit, not full width: {b1:?}");
    assert!(b2[0] > b1[0] + b1[2], "second button flows to the right: {b1:?} {b2:?}");
    assert!(near(b1[1], b2[1]));
    assert!(d[3] >= b1[3]);
}

#[test]
fn absolute_children_use_the_nearest_positioned_ancestor() {
    let e = engine(
        r#"<div id="host"><div id="mid"><div id="abs"></div></div></div>"#,
        "body{margin:0} #host{position:relative;margin:40px;width:300px;height:200px} #mid{padding:30px} #abs{position:absolute;right:10px;bottom:10px;width:50px;height:50px}",
        800.0,
        600.0,
    );
    let a = rect(&e, "abs");
    assert!(near(a[0], 40.0 + 300.0 - 10.0 - 50.0) && near(a[1], 40.0 + 200.0 - 10.0 - 50.0), "{a:?}");
}

#[test]
fn images_load_from_assets_and_size_boxes() {
    let mut png = Vec::new();
    {
        let img = image::RgbaImage::from_pixel(40, 20, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    }
    let mut assets = MapAssets::default();
    assets.0.insert("pic.png".into(), png);
    let src = r#"<html><body style="margin:0"><img id="i" src="pic.png"><img id="j" src="pic.png" style="width:80px"><img id="k" src="missing.png" width="10" height="10"></body></html>"#;
    let mut e = Engine::with_document(Document::parse(src), Box::new(assets));
    e.set_viewport(400.0, 300.0, 1.0);
    e.update(0.0);
    let (i, j) = (rect(&e, "i"), rect(&e, "j"));
    assert!(near(i[2], 40.0) && near(i[3], 20.0), "natural size: {i:?}");
    assert!(near(j[2], 80.0) && near(j[3], 40.0), "aspect ratio preserved: {j:?}");
    assert!(e.display_list().items.iter().any(|it| matches!(it, rendrix_gfx::Item::Image(_))));
    assert_eq!(e.take_image_uploads().len(), 1, "decoded once, shared by both elements");
}

#[test]
fn grid_layout_from_css() {
    let e = engine(
        r#"<div id="g"><div id="a"></div><div id="b"></div><div id="c"></div></div>"#,
        "body{margin:0} #g{display:grid;grid-template-columns:100px 1fr;gap:10px;width:310px} #g>div{height:20px} #c{grid-column:1 / span 2}",
        800.0,
        600.0,
    );
    let (a, b, c) = (rect(&e, "a"), rect(&e, "b"), rect(&e, "c"));
    assert!(near(a[2], 100.0) && near(b[0], 110.0) && near(b[2], 200.0), "{a:?} {b:?}");
    assert!(near(c[1], 30.0) && near(c[2], 310.0), "spans both columns on the next row: {c:?}");
}

#[test]
fn moved_nodes_pick_up_inherited_style_from_their_new_parent() {
    let mut e = engine(r#"<div id="red" style="color:rgb(255,0,0)"><span id="s">x</span></div><div id="blue" style="color:rgb(0,0,255)"></div>"#, "", 400.0, 300.0);
    let (s, blue) = (by_id(&e, "s"), by_id(&e, "blue"));
    assert_eq!(e.computed_value(s, "color"), "rgb(255, 0, 0)");
    e.doc.append_child(blue, s).unwrap();
    e.update(0.1);
    assert_eq!(e.computed_value(s, "color"), "rgb(0, 0, 255)", "stale cached style must not survive a re-parent");
}

#[test]
fn structural_selectors_restyle_siblings_on_insert_and_remove() {
    let mut e = engine("<ul id=u><li id=a>1</li><li id=b>2</li></ul>", "li{height:10px} li:first-child{color:rgb(1,1,1)} li:last-child{color:rgb(2,2,2)}", 400.0, 300.0);
    let (u, a, b) = (by_id(&e, "u"), by_id(&e, "a"), by_id(&e, "b"));
    assert_eq!((e.computed_value(a, "color"), e.computed_value(b, "color")), ("rgb(1, 1, 1)".into(), "rgb(2, 2, 2)".into()));
    let c = e.doc.create_element("li");
    e.doc.append_child(u, c).unwrap();
    e.update(0.1);
    assert_eq!(e.computed_value(b, "color"), "rgb(0, 0, 0)", "b is no longer last-child");
    assert_eq!(e.computed_value(c, "color"), "rgb(2, 2, 2)", "the new node is styled as last-child");
    e.doc.remove(a);
    e.update(0.2);
    assert_eq!(e.computed_value(b, "color"), "rgb(1, 1, 1)", "b became first-child");
}

#[test]
fn child_list_changes_do_not_restyle_unrelated_subtrees_without_structural_rules() {
    let mut e = engine("<div id=p><div id=k1 class=k></div><div id=k2 class=k></div></div>", ".k{height:5px}", 400.0, 300.0);
    let p = by_id(&e, "p");
    let before = e.stats.full_restyles;
    let n = e.doc.create_element("div");
    e.doc.set_attr(n, "class", "k");
    e.doc.append_child(p, n).unwrap();
    e.update(0.1);
    assert_eq!(e.stats.full_restyles, before);
    assert!(rect(&e, "k2")[3] > 0.0 && e.element_rect(n).is_some(), "the new node is styled and laid out");
}

#[test]
fn non_local_hover_rules_still_reach_descendants() {
    let mut e = engine("<div id=card class=card><span id=t>x</span></div>", ".card .t, .card:hover #t{color:rgb(9,9,9)} .card:hover #t{color:rgb(200,0,0)}", 400.0, 300.0);
    let (card, t) = (by_id(&e, "card"), by_id(&e, "t"));
    assert_eq!(e.computed_value(t, "color"), "rgb(0, 0, 0)");
    e.doc.set_hover_chain(Some(card));
    e.update(0.1);
    assert_eq!(e.computed_value(t, "color"), "rgb(200, 0, 0)", "ancestor :hover affects a descendant");
    e.doc.set_hover_chain(None);
    e.update(0.2);
    assert_eq!(e.computed_value(t, "color"), "rgb(0, 0, 0)");
}

#[test]
fn offscreen_content_is_culled_but_visible_content_and_hits_survive() {
    use rendrix_gfx::Item;
    let mut e = engine(r#"<div id="list"></div>"#, "body{margin:0} .row{height:20px;background:#333}", 300.0, 100.0);
    let list = by_id(&e, "list");
    for i in 0..500 {
        let d = e.doc.create_element("div");
        e.doc.set_attr(d, "class", "row");
        e.doc.set_attr(d, "id", &format!("r{i}"));
        e.doc.append_child(list, d).unwrap();
    }
    e.update(0.1);
    let rects = e.display_list().items.iter().filter(|i| matches!(i, Item::Rect(_))).count();
    assert!(rects <= 8, "only the ~5 visible rows are emitted, got {rects}");
    assert_eq!(e.hit_test(10.0, 45.0), Some(by_id(&e, "r2")));
    assert!(e.scroll_by(10.0, 10.0, 0.0, 1000.0));
    e.update(0.2);
    let rects = e.display_list().items.iter().filter(|i| matches!(i, Item::Rect(_))).count();
    assert!((4..=8).contains(&rects), "scrolled window still shows rows: {rects}");
    assert_eq!(e.hit_test(10.0, 5.0), Some(by_id(&e, "r50")));
}

#[test]
fn shadows_and_overflow_keep_partially_offscreen_boxes_alive() {
    use rendrix_gfx::Item;
    let e = engine(r#"<div id="a" style="position:absolute;left:10px;top:-60px;width:50px;height:50px;box-shadow:0 40px 30px #000"></div><div id="p" style="position:absolute;left:0;top:-200px;width:10px;height:10px"><div style="position:absolute;top:210px;left:0;width:20px;height:20px;background:#f00"></div></div>"#, "body{margin:0}", 200.0, 100.0);
    assert!(e.display_list().items.iter().any(|i| matches!(i, Item::Shadow(_))), "a box above the viewport whose shadow reaches in is still painted");
    assert!(e.display_list().items.iter().any(|i| matches!(i, Item::Rect(r) if r.rect[3] == 20.0)), "overflowing child of an offscreen parent is still painted");
}

#[test]
fn scene_hosts_emit_scene3d_items_with_border_box_rects() {
    use rendrix_gfx::Item;
    let e = engine(
        r#"<rendrix-scene id="s"></rendrix-scene><canvas id="c" data-3d width="300" height="150"></canvas><canvas id="plain" width="10" height="10"></canvas><div id="d"></div>"#,
        "body{margin:0} #s{width:200px;height:100px} #c{width:300px;height:150px}",
        800.0,
        600.0,
    );
    let list = e.display_list();
    assert!(list.has_3d, "scene hosts set the 3D flag");
    let scenes: Vec<_> = list.items.iter().filter_map(|i| if let Item::Scene3D(s) = i { Some(s) } else { None }).collect();
    assert_eq!(scenes.len(), 2, "one per scene host, got {}", scenes.len());
    let s = scenes.iter().find(|s| s.scene_id == by_id(&e, "s") as u64).expect("rendrix-scene item");
    assert!(near(s.rect[2], 200.0) && near(s.rect[3], 100.0), "border-box rect: {:?}", s.rect);
    assert!(scenes.iter().any(|s| s.scene_id == by_id(&e, "c") as u64), "canvas data-3d item");
    // The data-3d canvas is taken over by its scene: no 2D bitmap composite for it,
    // while the plain canvas keeps the existing Image path.
    let images: Vec<_> = list.items.iter().filter_map(|i| if let Item::Image(im) = i { Some(im.image) } else { None }).collect();
    assert!(!images.contains(&rendrix_gfx::canvas_image_id(by_id(&e, "c"))), "data-3d canvas emits no Image");
    assert!(images.contains(&rendrix_gfx::canvas_image_id(by_id(&e, "plain"))), "plain canvas keeps the Image path");

    // No 3D element anywhere: identical 2D behavior, flag clear.
    let e2 = engine(r#"<div id="d"></div><canvas id="plain" width="10" height="10"></canvas>"#, "body{margin:0}", 800.0, 600.0);
    assert!(!e2.display_list().has_3d);
    assert!(e2.display_list().items.iter().all(|i| !matches!(i, Item::Scene3D(_))));
}

#[test]
fn text_overflow_ellipsis_truncates_with_ellipsis() {
    use rendrix_gfx::Item;
    let e = engine(
        r#"<div id="a">Hello world this is a long line that must overflow</div>"#,
        "body{margin:0} #a{width:100px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:16px}",
        800.0,
        600.0,
    );
    let texts: Vec<String> = e
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.clone()).collect::<String>()) } else { None })
        .collect();
    assert!(!texts.is_empty(), "text is painted");
    let shown = texts.join("");
    assert!(shown.contains('…'), "truncated text ends with ellipsis: {shown:?}");
    assert!(!shown.contains("overflow"), "overflowing tail is cut: {shown:?}");
    // Without the flag the full text survives (no ellipsis).
    let full = engine(
        r#"<div id="a">Hello world this is a long line that must overflow</div>"#,
        "body{margin:0} #a{width:100px;white-space:nowrap;overflow:hidden;font-size:16px}",
        800.0,
        600.0,
    );
    let full_text: String = full
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.clone()).collect::<String>()) } else { None })
        .collect();
    assert!(full_text.contains("overflow") && !full_text.contains('…'), "no truncation without text-overflow:ellipsis: {full_text:?}");
}

#[test]
fn line_clamp_limits_visible_lines_with_ellipsis() {
    use rendrix_gfx::Item;
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
    let html = format!(r#"<div id="a">{long}</div>"#);
    let e = engine(
        &html,
        "body{margin:0} #a{width:80px;font-size:16px;line-height:20px;overflow:hidden;-webkit-line-clamp:2}",
        800.0,
        600.0,
    );
    let shown: String = e
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.clone()).collect::<String>()) } else { None })
        .collect();
    assert!(shown.contains('…'), "clamped text ends with ellipsis: {shown:?}");
    assert!(shown.len() < long.len(), "clamped text is shorter than the source: {shown:?}");
    // Without line-clamp the full text is painted.
    let full = engine(
        &html,
        "body{margin:0} #a{width:80px;font-size:16px;line-height:20px;overflow:hidden}",
        800.0,
        600.0,
    );
    let full_text: String = full
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.clone()).collect::<String>()) } else { None })
        .collect();
    assert_eq!(full_text, long, "no clamp keeps all text: {full_text:?}");
}

#[test]
fn container_query_uses_the_containers_box_size() {
    let e = engine(
        r#"<div id="box"><span id="child">x</span></div>"#,
        "body{margin:0} #box{width:200px;height:40px;container-type:inline-size;container-name:card} #child{color:red} \
         @container card (min-width:180px){#child{color:lime}} \
         @container card (min-width:400px){#child{background:blue}}",
        400.0,
        300.0,
    );
    // The first frame already restyles against the laid-out container.
    assert_eq!(e.computed_value(by_id(&e, "child"), "color"), "rgb(0, 255, 0)");
    assert_eq!(e.computed_value(by_id(&e, "child"), "background-color"), "rgba(0, 0, 0, 0)");
}

#[test]
fn container_units_resolve_against_the_nearest_container() {
    let mut e = engine(
        r#"<div id="outer"><div id="inner"><div id="a"></div></div></div><div id="free"></div><div id="inl" style="container-type:inline-size;width:100px"><div id="b" style="width:50cqw"></div></div>"#,
        "body{margin:0} #outer{width:400px;height:200px;container-type:size} \
         #inner{width:300px;padding:0 10px;container-type:inline-size} \
         #a{width:50cqw;height:10cqh} #free{width:10cqw;height:10px}",
        800.0,
        600.0,
    );
    e.update(1.0);
    let a = rect(&e, "a");
    assert!(near(a[2], 150.0), "cqw uses the inner container's content width: {a:?}");
    assert!(near(a[3], 20.0), "cqh skips the inline-size container: {a:?}");
    assert!(near(rect(&e, "free")[2], 80.0), "viewport fallback");
    assert!(near(rect(&e, "b")[2], 50.0), "inline style");
    let outer = by_id(&e, "inner");
    e.doc.set_attr(outer, "style", "width: 200px");
    e.update(2.0);
    e.update(3.0);
    assert!(near(rect(&e, "a")[2], 100.0), "follows a container resize: {:?}", rect(&e, "a"));
    assert!(!e.update(4.0).animating, "settles");
}

// `font-size:0` keeps every column's content equal, so the table width splits evenly.
const SPAN_CSS: &str = "body{margin:0} #t{width:300px} td,th{height:20px;padding:0;font-size:0}";

#[test]
fn table_colspan_and_rowspan_place_cells() {
    let e = engine(
        r#"<table id="t"><caption id="cap" style="height:10px">c</caption>
           <thead><tr><th id="h" colspan="3">h</th></tr></thead>
           <tbody><tr><td id="a" rowspan="2">a</td><td id="b">b</td><td id="c">c</td></tr>
           <tr><td id="d" colspan="2">d</td></tr>
           <tr><td id="e">e</td><td id="f" rowspan="0">f</td><td id="g">g</td></tr>
           <tr><td id="i">i</td><td id="j">j</td></tr></tbody></table>"#,
        SPAN_CSS,
        800.0,
        600.0,
    );
    let at = |id: &str, want: [f32; 4]| {
        let r = rect(&e, id);
        assert!((0..4).all(|i| near(r[i], want[i])), "{id}: {r:?} != {want:?}");
    };
    at("cap", [0.0, 0.0, 300.0, 10.0]);
    at("h", [0.0, 10.0, 300.0, 20.0]);
    at("a", [0.0, 30.0, 100.0, 40.0]);
    at("b", [100.0, 30.0, 100.0, 20.0]);
    at("c", [200.0, 30.0, 100.0, 20.0]);
    at("d", [100.0, 50.0, 200.0, 20.0]);
    at("e", [0.0, 70.0, 100.0, 20.0]);
    at("f", [100.0, 70.0, 100.0, 40.0]);
    at("i", [0.0, 90.0, 100.0, 20.0]);
    at("j", [200.0, 90.0, 100.0, 20.0]);
}

#[test]
fn table_spans_stay_correct_through_updates() {
    let mut e = engine(
        r#"<table id="t"><tr><td id="a">a</td><td id="b">b</td><td id="c">c</td></tr><tr><td id="d">d</td><td id="x">x</td></tr></table>"#,
        SPAN_CSS,
        800.0,
        600.0,
    );
    assert!(near(rect(&e, "b")[0], 100.0));
    let a = by_id(&e, "a");
    e.doc.set_attr(a, "colspan", "2");
    e.update(1.0);
    // The first row is now four columns wide.
    assert!(near(rect(&e, "a")[2], 150.0) && near(rect(&e, "b")[0], 150.0), "{:?} {:?}", rect(&e, "a"), rect(&e, "b"));
    assert!(near(rect(&e, "c")[0], 225.0) && near(rect(&e, "x")[0], 75.0), "{:?}", rect(&e, "c"));
    e.doc.set_attr(a, "style", "display:none");
    e.update(2.0);
    assert!(near(rect(&e, "b")[0], 0.0), "hidden cells leave the grid: {:?}", rect(&e, "b"));
    e.doc.set_attr(a, "style", "");
    e.doc.remove_attr(a, "colspan");
    e.update(3.0);
    assert!(near(rect(&e, "a")[2], 100.0) && near(rect(&e, "b")[0], 100.0), "{:?} {:?}", rect(&e, "a"), rect(&e, "b"));
}

#[test]
fn tables_collapse_to_a_grid() {
    let e = engine(
        r#"<table id="t"><tr><td id="a">a</td><td id="b">b</td></tr><tr><td id="c">c</td><td id="d">d</td></tr></table>"#,
        "body{margin:0} #t{width:300px} td{font-size:0;height:20px}",
        800.0,
        600.0,
    );
    let (a, b, c, d) = (rect(&e, "a"), rect(&e, "b"), rect(&e, "c"), rect(&e, "d"));
    assert!(near(a[0], 0.0) && near(a[2], 150.0), "first cell, first column: {a:?}");
    assert!(near(b[0], 150.0) && near(b[2], 150.0), "second cell shares the row: {b:?}");
    assert!(near(b[1], a[1]), "same row: {a:?} {b:?}");
    assert!(near(c[0], 0.0) && near(c[1], 20.0), "second row below the first: {c:?}");
    assert!(near(d[0], 150.0) && near(d[1], 20.0), "{d:?}");
}

#[test]
fn table_sections_caption_and_columns() {
    let e = engine(
        r#"<table id="t"><caption id="cap">cap</caption><colgroup><col><col></colgroup><thead><tr><td id="h">h</td><td>h2</td></tr></thead><tbody><tr><td id="a">a</td><td id="b">b</td></tr></tbody></table>"#,
        "body{margin:0} #t{width:200px} td{font-size:0;height:10px}",
        800.0,
        600.0,
    );
    let (cap, h, a, b) = (rect(&e, "cap"), rect(&e, "h"), rect(&e, "a"), rect(&e, "b"));
    assert!(near(cap[0], 0.0) && near(cap[2], 200.0), "caption spans the table width: {cap:?}");
    assert!(near(h[1], cap[1] + cap[3]), "header row below the caption: {h:?} {cap:?}");
    assert!(near(a[1], b[1]), "body cells share a row: {a:?} {b:?}");
    assert!(near(a[2], 100.0) && near(b[2], 100.0) && near(b[0], 100.0), "two equal columns: {a:?} {b:?}");
    assert!(a[1] > h[1], "tbody below thead: {a:?} {h:?}");
}

#[test]
fn explicit_table_display_values_become_grid_like() {
    // Author-specified table roles (not just UA defaults for <table>/<tr>/<td>).
    let e = engine(
        r#"<div id="t"><div id="r"><div id="a">a</div><div id="b">b</div></div></div>"#,
        "body{margin:0} #t{display:table;width:200px} #r{display:table-row} #a,#b{display:table-cell;height:10px}",
        800.0,
        600.0,
    );
    let (a, b) = (rect(&e, "a"), rect(&e, "b"));
    assert!(near(a[2], 100.0) && near(b[0], 100.0) && near(b[1], a[1]), "{a:?} {b:?}");
}

#[test]
fn floats_pin_to_the_content_edges() {
    let e = engine(
        r#"<div id="wrap"><div id="fl">f</div><div id="fr">g</div></div>"#,
        "body{margin:0} #wrap{width:300px} #fl{float:left;width:100px;height:40px} #fr{float:right;width:120px;height:30px}",
        800.0,
        600.0,
    );
    let (fl, fr) = (rect(&e, "fl"), rect(&e, "fr"));
    assert!(near(fl[0], 0.0) && near(fl[2], 100.0), "left float at the inline start: {fl:?}");
    assert!(near(fr[0], 180.0) && near(fr[2], 120.0), "right float at the inline end: {fr:?}");
    assert_eq!(e.computed_value(by_id(&e, "fl"), "float"), "left");
    assert_eq!(e.computed_value(by_id(&e, "fr"), "float"), "right");
}

#[test]
fn floats_pack_side_by_side_on_one_line() {
    let e = engine(
        r#"<div id="wrap"><div id="a">a</div><div id="b">b</div></div>"#,
        "body{margin:0} #wrap{width:300px} #a,#b{float:left;width:100px;height:40px}",
        800.0,
        600.0,
    );
    let (a, b) = (rect(&e, "a"), rect(&e, "b"));
    assert!(near(a[0], 0.0) && near(a[1], 0.0), "first float at the start of the line: {a:?}");
    assert!(near(b[0], 100.0) && near(b[1], 0.0), "second float beside it, not below: {b:?}");
}

#[test]
fn a_float_that_does_not_fit_wraps_to_the_next_line() {
    let e = engine(
        r#"<div id="wrap"><div id="a">a</div><div id="b">b</div><div id="c">c</div></div>"#,
        "body{margin:0} #wrap{width:300px} #a,#b,#c{float:left;width:120px;height:40px}",
        800.0,
        600.0,
    );
    let (a, b, c) = (rect(&e, "a"), rect(&e, "b"), rect(&e, "c"));
    assert!(near(a[0], 0.0) && near(b[0], 120.0) && near(a[1], b[1]), "two per 300px line: {a:?} {b:?}");
    assert!(near(c[0], 0.0) && near(c[1], 40.0), "the third starts the next line: {c:?}");
}

#[test]
fn a_right_float_sits_beside_a_left_float() {
    let e = engine(
        r#"<div id="wrap"><div id="a">a</div><div id="b">b</div></div>"#,
        "body{margin:0} #wrap{width:300px} #a{float:left;width:100px;height:40px} #b{float:right;width:80px;height:20px}",
        800.0,
        600.0,
    );
    let (a, b) = (rect(&e, "a"), rect(&e, "b"));
    assert!(near(a[0], 0.0) && near(b[0], 220.0), "pinned to opposite edges: {a:?} {b:?}");
    assert!(near(a[1], b[1]) && near(a[1], 0.0), "both on the same line: {a:?} {b:?}");
}

#[test]
fn floats_with_different_heights_share_a_line() {
    // The short float keeps its line; a following float starts a new line only if the first
    // one's bottom edge is still in the way.
    let e = engine(
        r#"<div id="wrap"><div id="a">a</div><div id="b">b</div><div id="c">c</div></div>"#,
        "body{margin:0} #wrap{width:300px} #a,#c{float:left;width:100px;height:40px} #b{float:left;width:100px;height:10px}",
        800.0,
        600.0,
    );
    let (a, b, c) = (rect(&e, "a"), rect(&e, "b"), rect(&e, "c"));
    assert!(near(a[0], 0.0) && near(b[0], 100.0) && near(c[0], 200.0), "three to a 300px line: {a:?} {b:?} {c:?}");
    assert!(near(a[1], 0.0) && near(c[1], 0.0), "all on the first line: {a:?} {c:?}");
}

#[test]
fn an_auto_width_float_shrinks_to_its_content() {
    let e = engine(
        r#"<div id="wrap"><div id="fl">float text</div></div><span id="ref">float text</span>"#,
        "body{margin:0} #wrap{width:300px} #fl,#ref{font-size:13px;white-space:nowrap} #fl{float:left}",
        800.0,
        600.0,
    );
    let (fl, r) = (rect(&e, "fl"), rect(&e, "ref"));
    assert!(fl[2] < 150.0, "not the 300px block width: {fl:?}");
    assert!((fl[2] - r[2]).abs() < 2.0, "as wide as its text: {fl:?} {r:?}");
}

#[test]
fn clear_below_packed_floats() {
    let e = engine(
        r#"<div id="wrap"><div id="a">a</div><div id="b">b</div><div id="p">p</div></div>"#,
        "body{margin:0} #wrap{width:300px} #a,#b{float:left;width:100px;height:40px} #p{clear:left;height:10px;margin-top:-30px}",
        800.0,
        600.0,
    );
    let p = rect(&e, "p");
    assert!(near(p[1], 40.0), "clear goes below both packed floats: {p:?}");
}

#[test]
fn clear_pushes_boxes_below_preceding_floats() {
    let e = engine(
        r#"<div id="wrap"><div id="fl">f</div><div id="pulled">p</div></div>"#,
        "body{margin:0} #wrap{width:300px} #fl{float:left;width:100px;height:60px} #pulled{clear:left;height:20px;margin-top:-40px}",
        800.0,
        600.0,
    );
    let (fl, p) = (rect(&e, "fl"), rect(&e, "pulled"));
    assert!(near(fl[3], 60.0));
    assert!(near(p[1], 60.0), "clear:left starts below the float bottom: {p:?}");
    assert_eq!(e.computed_value(by_id(&e, "pulled"), "clear"), "left");
}

#[test]
fn multicol_splits_children_into_equal_tracks() {
    let e = engine(
        r#"<div id="mc"><div id="a">a</div><div id="b">b</div><div id="c">c</div><div id="d">d</div></div>"#,
        "body{margin:0} #mc{column-count:2;width:300px} #mc>div{height:10px}",
        800.0,
        600.0,
    );
    let (a, b, c, d) = (rect(&e, "a"), rect(&e, "b"), rect(&e, "c"), rect(&e, "d"));
    assert!(near(a[0], 0.0) && near(a[2], 150.0), "{a:?}");
    assert!(near(b[0], 150.0) && near(b[2], 150.0) && near(b[1], a[1]), "{b:?}");
    assert!(near(c[0], 0.0) && near(c[1], 10.0), "{c:?}");
    assert!(near(d[0], 150.0) && near(d[1], 10.0), "{d:?}");
    assert_eq!(e.computed_value(by_id(&e, "mc"), "column-count"), "2");
}

#[test]
fn multicol_column_width_derives_a_count_and_span_all_stretches() {
    let e = engine(
        r#"<div id="mc"><div id="a">a</div><div id="s">s</div><div id="b">b</div></div>"#,
        "body{margin:0} #mc{column-width:200px;width:800px} #mc>div{height:10px} #s{column-span:all}",
        800.0,
        600.0,
    );
    let (a, s) = (rect(&e, "a"), rect(&e, "s"));
    assert!(near(a[2], 200.0), "800px / 200px columns: {a:?}");
    assert!(near(s[2], 800.0), "column-span:all stretches across every track: {s:?}");
}

#[test]
fn container_sizes_settle_within_one_update() {
    let mut e = engine(
        r#"<div id="o"><div id="m"><div id="a"></div></div></div>"#,
        "body{margin:0} #o{width:400px;container-type:inline-size} #m{width:50cqw;container-type:inline-size} #a{width:50cqw;height:10px}",
        800.0,
        600.0,
    );
    let first = e.update(1.0);
    assert!(near(rect(&e, "a")[2], 100.0), "nested containers resolve in the first frame: {:?}", rect(&e, "a"));
    assert!(!first.animating);
    let o = by_id(&e, "o");
    e.doc.set_attr(o, "style", "width: 600px");
    e.update(2.0);
    assert!(near(rect(&e, "a")[2], 150.0), "{:?}", rect(&e, "a"));
}

#[test]
fn logical_units_follow_the_writing_mode() {
    let mut e = engine(
        r#"<div id="c"><div id="h"></div><div id="v"></div></div>"#,
        "body{margin:0} #c{width:400px;height:200px;container-type:size} \
         #h{inline-size:10cqi;block-size:10cqb} \
         #v{writing-mode:vertical-rl;inline-size:10cqi;block-size:10cqb}",
        800.0,
        600.0,
    );
    e.update(1.0);
    let (h, v) = (rect(&e, "h"), rect(&e, "v"));
    assert!(near(h[2], 40.0) && near(h[3], 20.0), "{h:?}");
    // Vertical: the inline axis is the height, so `inline-size: 10cqi` is 10% of the container height.
    assert!(near(v[2], 40.0) && near(v[3], 20.0), "{v:?}");
}

#[test]
fn writing_mode_vertical_maps_logical_sizes_and_reports_itself() {
    // `inline-size` is the height in a vertical mode and `block-size` is the width; a plain
    // `width`/`height` stays physical.
    let e = engine(
        r#"<div id="v">text</div>"#,
        "body{margin:0} #v{writing-mode:vertical-rl;inline-size:50px;block-size:120px}",
        800.0,
        600.0,
    );
    let v = by_id(&e, "v");
    let r = rect(&e, "v");
    assert!(near(r[3], 50.0), "inline-size is the height: {r:?}");
    assert!(near(r[2], 120.0), "block-size is the width: {r:?}");
    assert_eq!(e.computed_value(v, "writing-mode"), "vertical-rl");

    let lr = engine(r#"<div id="v"></div>"#, "body{margin:0} #v{writing-mode:vertical-lr}", 800.0, 600.0);
    assert_eq!(lr.computed_value(by_id(&lr, "v"), "writing-mode"), "vertical-lr");
}

#[test]
fn table_columns_size_to_their_content() {
    let e = engine(
        r#"<table id="t"><tr><td id="a">x</td><td id="b">a considerably longer piece of cell text</td></tr></table>"#,
        "body{margin:0} #t{width:600px} td{padding:0}",
        800.0,
        600.0,
    );
    let (a, b) = (rect(&e, "a"), rect(&e, "b"));
    assert!(b[2] > a[2] + 100.0, "the long column is wider: {a:?} {b:?}");
    assert!(near(a[2] + b[2], 600.0), "columns fill the table: {a:?} {b:?}");
}

#[test]
fn auto_width_table_shrinks_to_fit_its_columns() {
    // No `width` on the table: it takes the sum of its columns, not the body width.
    let e = engine(
        r#"<table id="t"><colgroup><col width="60"><col width="40"></colgroup><tr><td id="a">a</td><td id="b">b</td></tr></table>"#,
        "body{margin:0} td{height:10px;padding:0;font-size:0}",
        800.0,
        600.0,
    );
    let (t, a, b) = (rect(&e, "t"), rect(&e, "a"), rect(&e, "b"));
    assert!(near(t[2], 100.0), "shrunk to the declared columns, not the 800px body: {t:?}");
    assert!(near(a[2], 60.0) && near(b[0], 60.0) && near(b[2], 40.0), "{a:?} {b:?}");
}

#[test]
fn auto_width_table_sizes_to_its_content() {
    // Content-sized columns: the table is as wide as the text needs at max-content.
    let e = engine(
        r#"<table id="t"><tr><td id="a">wide text here</td></tr></table><span id="ref">wide text here</span>"#,
        "body{margin:0} table,td{padding:0;margin:0} td,#ref{white-space:nowrap;font-size:13px}",
        800.0,
        600.0,
    );
    let (t, a, r) = (rect(&e, "t"), rect(&e, "a"), rect(&e, "ref"));
    assert!(t[2] > 40.0 && t[2] < 300.0, "content-sized, far narrower than the body: {t:?}");
    assert!(near(t[2], a[2]), "the single column is the table: {t:?} {a:?}");
    assert!((a[2] - r[2]).abs() < 2.0, "same text as the reference span: {a:?} {r:?}");
}

#[test]
fn auto_width_table_clamps_to_a_narrow_container() {
    // Content wider than the container: the table takes the container, not max-content.
    let e = engine(
        r#"<div id="wrap"><table id="t"><tr><td id="a">one two three four five six seven eight</td></tr></table></div>"#,
        "body{margin:0} #wrap{width:120px} td{padding:0;font-size:13px}",
        800.0,
        600.0,
    );
    let (t, a) = (rect(&e, "t"), rect(&e, "a"));
    assert!(near(t[2], 120.0), "min(available, max-content): {t:?}");
    assert!(near(a[2], 120.0), "the column takes the clamped width: {a:?}");
    assert!(t[3] > 20.0, "the text wraps inside it: {t:?}");
}

#[test]
fn table_layout_fixed_ignores_content_widths() {
    let e = engine(
        r#"<table id="t"><colgroup><col width="60"><col></colgroup>
           <tr><td id="a">a very long cell that would widen its column</td><td id="b">b</td></tr></table>"#,
        "body{margin:0} #t{table-layout:fixed;width:200px} td{padding:0;height:10px;font-size:0}",
        800.0,
        600.0,
    );
    let (a, b) = (rect(&e, "a"), rect(&e, "b"));
    assert!(near(a[2], 60.0), "the declared column keeps its width: {a:?}");
    assert!(near(b[2], 140.0) && near(b[0], 60.0), "the rest goes to the undeclared column: {b:?}");
}

#[test]
fn table_layout_fixed_shares_the_width_equally_without_declarations() {
    let e = engine(
        r#"<table id="t"><tr><td id="a">a</td><td id="b">b</td><td id="c">c</td></tr></table>"#,
        "body{margin:0} #t{table-layout:fixed;width:300px} td{padding:0;height:10px;font-size:0}",
        800.0,
        600.0,
    );
    let cols: Vec<f32> = ["a", "b", "c"].iter().map(|id| rect(&e, id)[2]).collect();
    assert!(cols.iter().all(|w| near(*w, 100.0)), "three equal columns: {cols:?}");
}

#[test]
fn computed_width_and_table_layout_are_reported() {
    let e = engine(
        r#"<table id="t"><tr><td>x</td></tr></table>"#,
        "body{margin:0} #t{table-layout:fixed}",
        800.0,
        600.0,
    );
    let t = by_id(&e, "t");
    // `width` reports the used width (as browsers do), which is the shrink-to-fit result.
    assert_eq!(e.computed_value(t, "width"), format!("{}px", rect(&e, "t")[2]));
    let w = rect(&e, "t")[2];
    assert!(w > 0.0 && w < 24.0, "shrunk to its one short cell, not the 800px body: {w} (font metrics differ per platform)");
    assert_eq!(e.computed_value(t, "table-layout"), "fixed");
}

#[test]
fn table_column_widths_come_from_cols_and_cells() {
    let mut e = engine(
        r#"<table id="t"><colgroup><col id="c1" width="50"><col style="width: 25%"><col></colgroup>
           <tr><td id="a"></td><td id="b"></td><td id="c"></td></tr></table>
           <table id="u"><tr><td id="d" style="width: 100px"></td><td id="e"></td></tr><tr><td></td><td></td></tr></table>
           <table id="v"><colgroup span="2" width="10"></colgroup><col width="20"><tr><td id="f"></td><td></td><td id="g"></td></tr></table>"#,
        "body{margin:0} table{width:400px} td{height:10px;padding:0}",
        800.0,
        600.0,
    );
    let widths = |e: &Engine, ids: [&str; 2]| ids.map(|i| rect(e, i)[2]);
    assert!(near(rect(&e, "a")[2], 50.0) && near(rect(&e, "b")[2], 100.0) && near(rect(&e, "c")[2], 250.0), "{:?} {:?}", rect(&e, "a"), rect(&e, "b"));
    assert_eq!(widths(&e, ["d", "e"]), [100.0, 300.0]);
    assert_eq!(widths(&e, ["f", "g"]), [100.0, 200.0], "all columns sized: shared in proportion");
    let (c1, d) = (by_id(&e, "c1"), by_id(&e, "d"));
    e.doc.set_attr(c1, "width", "80");
    e.doc.set_attr(d, "style", "width: 150px");
    e.update(1.0);
    assert!(near(rect(&e, "a")[2], 80.0), "{:?}", rect(&e, "a"));
    assert_eq!(widths(&e, ["d", "e"]), [150.0, 250.0]);
    e.doc.set_attr(d, "style", "");
    e.update(2.0);
    assert_eq!(widths(&e, ["d", "e"]), [200.0, 200.0], "the request is withdrawn");
}


/// The same bundled face, offered to `@font-face` in three containers. `@font-face` registers a face
/// under the family name inside the font file, so the `font-family` here is the fixture's own.
fn font_face_engine(container: &str, bytes: &[u8], family: &str) -> Engine {
    let mut assets = MapAssets::default();
    assets.0.insert(container.to_string(), bytes.to_vec());
    let css = format!(
        "@font-face{{font-family:'Rendrix Woff Fixture';src:url(\"{container}\")}} \
         body{{margin:0}} #t{{font-family:{family};font-size:16px;white-space:nowrap;display:inline-block}}"
    );
    let src = format!("<html><head><style>{css}</style></head><body><span id=\"t\">The quick brown fox</span></body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(assets));
    e.set_viewport(800.0, 600.0, 1.0);
    e.update(0.0);
    e
}

#[test]
fn font_face_web_font_containers_measure_like_the_bare_font() {
    const TTF: &[u8] = include_bytes!("../../rendrix-gfx/tests/fixtures/fixture.ttf");
    const WOFF: &[u8] = include_bytes!("../../rendrix-gfx/tests/fixtures/fixture.woff");
    const WOFF2: &[u8] = include_bytes!("../../rendrix-gfx/tests/fixtures/fixture.woff2");
    let family = "'Rendrix Woff Fixture'";
    let ttf = rect(&font_face_engine("fixture.ttf", TTF, family), "t")[2];
    let woff = rect(&font_face_engine("fixture.woff", WOFF, family), "t")[2];
    let woff2 = rect(&font_face_engine("fixture.woff2", WOFF2, family), "t")[2];
    let fallback = rect(&font_face_engine("fixture.woff2", WOFF2, "monospace"), "t")[2];
    assert!(ttf > 50.0, "the fixture face laid the text out: {ttf}");
    assert!(near(woff2, ttf), "WOFF2 in @font-face lays out exactly like the TTF: {woff2} vs {ttf}");
    assert!(near(woff, ttf), "WOFF in @font-face lays out exactly like the TTF: {woff} vs {ttf}");
    assert!(!near(fallback, ttf), "a control family must not match, or the comparison proves nothing: {fallback} vs {ttf}");
}

#[test]
fn text_wraps_around_a_float() {
    // Same paragraph, with and without a floated box beside it: the wrapped one needs more lines,
    // so it is taller, while its width is unchanged.
    let text = r#"<div id="wrap"><div id="fl"></div><p id="txt">The quick brown fox jumps over the lazy dog and then keeps running well past the float.</p></div>"#;
    let common = "body{margin:0} #wrap{width:240px} #txt{margin:0;font-size:16px;line-height:20px} #fl{width:120px;height:60px}";
    let plain = engine(text, common, 800.0, 600.0);
    let floated = engine(text, &format!("{common} #fl{{float:left}}"), 800.0, 600.0);
    let (p_rect, f_rect) = (rect(&plain, "txt"), rect(&floated, "txt"));
    assert!(near(f_rect[2], p_rect[2]), "the block keeps the full width: {} vs {}", f_rect[2], p_rect[2]);
    assert!(f_rect[3] > p_rect[3] + 10.0, "lines shortened beside the float need more room: {} vs {}", f_rect[3], p_rect[3]);
    let fl = rect(&floated, "fl");
    assert!(near(fl[0], 0.0) && near(fl[2], 120.0), "the float itself is still at the content edge: {fl:?}");
}

#[test]
fn stacked_floats_narrow_different_line_bands() {
    // Two left floats that cannot share a 240px line: text is inset by 140 beside the first,
    // 120 beside the second (their line bands differ by height too).
    let html = r#"<div id="wrap"><div id="fa"></div><div id="fb"></div><p id="txt">The quick brown fox jumps over the lazy dog and then keeps running well past both floats in this block.</p></div>"#;
    let css = "body{margin:0} #wrap{width:240px} #txt{margin:0;font-size:16px;line-height:20px} #fa,#fb{float:left;height:40px} #fa{width:140px} #fb{width:120px}";
    let inline_css = "body{margin:0} #wrap{width:240px} #txt{margin:0;font-size:16px;line-height:20px} #fa,#fb{height:40px} #fa{width:140px} #fb{width:120px}";
    let stacked = engine(html, css, 800.0, 600.0);
    let alone = engine(html, inline_css, 800.0, 600.0);
    assert!(rect(&stacked, "txt")[3] > rect(&alone, "txt")[3], "the wrapped paragraph is taller than the unwrapped one");
    assert!(rect(&stacked, "fb")[1] >= rect(&stacked, "fa")[1] + 40.0 - 0.5, "the second float stacks below the first");
}

#[test]
fn validation_bubble_is_painted_inside_the_viewport_and_clears() {
    use rendrix_gfx::Item;
    let mut e = engine(
        r#"<div id="spacer"></div><input id="i">"#,
        "body{margin:0;padding:10px} #spacer{height:70px} input{display:block;width:200px;height:24px}",
        320.0,
        240.0,
    );
    let n = by_id(&e, "i");
    e.show_validation_bubble(n, "Please fill out this field.");
    e.set_time(0.1);
    e.update(0.1);
    let bubble = e.validation_bubble_rect().expect("the bubble is placed");
    let control = rect(&e, "i");
    assert!(bubble[1] >= control[1] + control[3] - 0.5, "below the control: {bubble:?} vs {control:?}");
    assert!(bubble[0] >= 0.0 && bubble[0] + bubble[2] <= 320.0 + 0.5, "inside the viewport: {bubble:?}");
    assert!(bubble[3] > 10.0, "tall enough for the message: {bubble:?}");
    let items = &e.display_list().items;
    assert!(matches!(items.last(), Some(Item::Text(_))), "the message is painted after the document");
    assert_eq!(e.validation_bubble(), Some((n, "Please fill out this field.")));

    e.dismiss_validation_bubble(Some(n));
    e.set_time(0.2);
    e.update(0.2);
    assert!(e.validation_bubble_rect().is_none(), "a dismissed bubble leaves the frame");
    assert!(!matches!(e.display_list().items.last(), Some(Item::Text(_))), "and is no longer painted");
}

#[test]
fn validation_bubble_flips_above_a_control_near_the_bottom() {
    let mut e = engine(
        r#"<div id="spacer"></div><input id="i">"#,
        "body{margin:0;padding:10px} #spacer{height:200px} input{display:block;width:200px;height:24px}",
        320.0,
        240.0,
    );
    let n = by_id(&e, "i");
    e.show_validation_bubble(n, "Please fill out this field.");
    e.set_time(0.1);
    e.update(0.1);
    let bubble = e.validation_bubble_rect().expect("placed");
    let control = rect(&e, "i");
    assert!(bubble[1] + bubble[3] <= control[1] + 0.5, "no room below, so the bubble sits above: {bubble:?} vs {control:?}");
    assert!(bubble[1] >= 0.0, "still inside the viewport: {bubble:?}");
}

// ----- `<video>`: the picture paint path -----------------------------------------------------

/// Every `Image` item whose texture id is the one a `<video>` node owns.
fn video_quads(e: &Engine) -> Vec<rendrix_gfx::ImageItem> {
    let id = by_id(e, "v");
    let wanted = rendrix_gfx::video_image_id(id);
    e.display_list().items.iter().filter_map(|i| if let rendrix_gfx::Item::Image(im) = i { (im.image == wanted).then(|| im.clone()) } else { None }).collect()
}

#[test]
fn a_video_frame_lays_out_at_its_intrinsic_size_and_paints_like_an_image() {
    // No CSS size: the element takes its intrinsic size from the first frame.
    let mut e = engine(r#"<video id="v" src="movie.mp4"></video>"#, "body{margin:0}", 800.0, 600.0);
    assert!(video_quads(&e).is_empty(), "nothing to paint before a frame arrives");
    assert!(near(rect(&e, "v")[2], 300.0), "replaced-element default before the first frame: {:?}", rect(&e, "v"));

    let frame = vec![255u8; 64 * 32 * 4];
    e.set_video_frame(by_id(&e, "v"), 64, 32, frame);
    e.update(0.1);
    let r = rect(&e, "v");
    assert!(near(r[2], 64.0) && near(r[3], 32.0), "intrinsic size from the picture: {r:?}");
    let quads = video_quads(&e);
    assert_eq!(quads.len(), 1, "one textured quad for the video");
    assert!(near(quads[0].rect[2], 64.0) && near(quads[0].rect[3], 32.0), "{:?}", quads[0].rect);
    assert_eq!(quads[0].uv, [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn a_new_video_frame_repaints_without_re_solving_layout() {
    let mut e = engine(r#"<video id="v" src="movie.mp4" style="width:120px;height:60px;object-fit:cover"></video>"#, "body{margin:0}", 800.0, 600.0);
    e.set_video_frame(by_id(&e, "v"), 64, 32, vec![0u8; 64 * 32 * 4]);
    e.update(0.1);
    let (frames, layouts) = (e.stats.frames, e.stats.layouts);

    e.set_video_frame(by_id(&e, "v"), 64, 32, vec![9u8; 64 * 32 * 4]);
    let info = e.update(0.2);
    assert!(info.repainted, "a new frame repaints");
    assert_eq!(e.stats.frames, frames + 1, "exactly one frame for the new picture");
    assert_eq!(e.stats.layouts, layouts, "no layout re-solve for a frame that keeps its size");

    // object-fit: cover crops vertically: the quad is the content box, the uv shows the crop.
    let quads = video_quads(&e);
    assert_eq!(quads.len(), 1);
    assert!(near(quads[0].rect[2], 120.0) && near(quads[0].rect[3], 60.0), "{:?}", quads[0].rect);
    assert!(near(quads[0].uv[3], 0.5), "2:1 picture in a 2:1 box needs no crop: {:?}", quads[0].uv);
}

#[test]
fn clearing_and_freeing_a_video_stops_painting_it() {
    let mut e = engine(r#"<video id="v" src="movie.mp4" style="width:80px;height:40px"></video>"#, "body{margin:0}", 800.0, 600.0);
    let v = by_id(&e, "v");
    e.set_video_frame(v, 32, 16, vec![0u8; 32 * 16 * 4]);
    e.update(0.1);
    assert_eq!(video_quads(&e).len(), 1);
    e.clear_video_frame(v);
    e.update(0.2);
    assert!(video_quads(&e).is_empty(), "an unloaded element paints nothing");
    assert!(e.video_size(v).is_none());
}

#[test]
fn viewport_only_resize_syncs_the_root_and_matches_a_fresh_layout() {
    let html = r#"<div id="row"><span id="t">some text that wraps when the row narrows down</span><div id="f"></div></div><div id="pct"></div>"#;
    let css = "body{margin:0} #row{display:flex;gap:8px;padding:4px} #t{flex:1} #f{width:30%;height:10px} #pct{width:50%;height:20px}";
    let mut e = engine(html, css, 800.0, 600.0);
    e.set_viewport(300.0, 600.0, 1.0);
    e.update(0.1);
    assert_eq!(e.layout.last_synced_nodes, 1, "unchanged boxes keep their Taffy nodes");
    let fresh = engine(html, css, 300.0, 600.0);
    for id in ["row", "t", "f", "pct"] {
        assert_eq!(rect(&e, id), rect(&fresh, id), "#{id} after resize");
    }
}

#[test]
fn retiring_nodes_cancels_pending_video_and_canvas_uploads_before_id_reuse() {
    let mut e = engine("", "", 64.0, 64.0);
    let canvas = e.doc.create_element("canvas");
    let video = e.doc.create_element("video");
    e.canvases.with_canvas(canvas, 2, 2, |c| c.mark_full());
    e.canvases.mark_dirty(canvas);
    e.scenes_mut().upsert_json(canvas as u64, "{}").unwrap();
    e.set_video_frame(video, 2, 2, vec![255; 16]);
    e.doc.collect_garbage();
    e.take_freed_for_js();
    assert!(e.canvases.pending_for().is_empty());
    assert!(e.canvases.take_uploads().is_empty());
    assert!(e.take_video_uploads().is_empty());
    assert!(e.scenes_mut().is_empty());
    let retired = e.take_retired_images();
    assert!(retired.contains(&rendrix_gfx::canvas_image_id(canvas)));
    assert!(retired.contains(&rendrix_gfx::video_image_id(video)));
    assert!(e.take_retired_images().is_empty());
}
